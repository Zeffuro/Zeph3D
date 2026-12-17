use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use tempfile::{NamedTempFile, TempDir};
use zeph_asset::{
    Asset, AssetId, AssetKind, ContentHash, CookedAssetDir, Dependency, DependencyKind,
    EnvironmentMap, FontAsset, Mesh, SkinAsset, Texture, encode, read_file,
};

const COOK_TEXTURE_CACHE: &str = "ZEPH_COOK_SHARED_TEXTURE_CACHE";

use super::{
    BrowserKind,
    intake::StagedSources,
    jobs::{JobProgress, check_regular, project_root, require_absent},
    source::{self, GltfInput},
    texture_policy::{Encoding, NewMesh, Project},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::editor) struct ImportRequest {
    pub kind: BrowserKind,
    pub source: PathBuf,
    pub id: AssetId,
    #[serde(default)]
    pub cooker: Option<PathBuf>,
    #[serde(default)]
    pub mesh_lods: bool,
    #[serde(default)]
    pub texture_encoding: Option<Encoding>,
}

impl ImportRequest {
    pub fn validate(&self) -> Result<()> {
        let (_, namespace) = self
            .kind
            .import_namespace()
            .context("Choose a supported asset type")?;
        ensure!(
            self.kind.accepts_import(&self.source),
            "Unsupported extension for {} import",
            self.kind.label()
        );
        ensure!(
            self.kind == BrowserKind::Mesh || !self.mesh_lods,
            "LOD generation is available for static mesh imports"
        );
        ensure!(
            self.kind == BrowserKind::Mesh || self.texture_encoding.is_none(),
            "Texture encoding is available for static mesh imports"
        );
        ensure!(
            self.id
                .as_str()
                .split_once('/')
                .is_some_and(|(prefix, _)| prefix == namespace),
            "Asset ID must start with {namespace}/"
        );
        ensure!(
            self.cooker.as_ref().is_none_or(|path| path.is_absolute()),
            "The cooker executable path must be absolute"
        );
        source::path_id(&self.source)?;
        Ok(())
    }
}

#[cfg(windows)]
pub(super) fn browse_source(
    root: &Path,
    selected_kind: Option<BrowserKind>,
) -> Result<Option<(PathBuf, BrowserKind)>> {
    let Some(path) = crate::platform::browse_asset_source(root)? else {
        return Ok(None);
    };
    let root = root.canonicalize()?;
    let absolute = path.canonicalize()?;
    let relative = absolute
        .strip_prefix(&root)
        .context("Choose a file under this project's source folder")?;
    let portable = source::portable_path(relative)?;
    source::path_id(&portable)?;
    let kind = selected_kind
        .filter(|kind| kind.accepts_import(&portable))
        .or_else(|| BrowserKind::import_kind(&portable))
        .context("Unsupported asset source file type")?;
    Ok(Some((portable, kind)))
}

pub(super) struct StagedImport {
    policy: Option<NewMesh>,
    root: PathBuf,
    relative: PathBuf,
    candidate: NamedTempFile,
    id: AssetId,
    shared: Vec<Dependency>,
    shared_directory: PathBuf,
    _scratch: TempDir,
    inputs: Vec<(PathBuf, ContentHash)>,
}

pub(super) struct CookBatch {
    _scratch: TempDir,
    shared_directory: PathBuf,
    cache: PathBuf,
}

impl CookBatch {
    pub fn new(root: &Path) -> Result<Self> {
        let scratch = tempfile::Builder::new()
            .prefix(".zeph-import-batch-")
            .tempdir_in(root)?;
        let shared_directory = scratch.path().join("assets");
        let cache = scratch.path().join("texture-cache");
        fs::create_dir(&cache)?;
        Ok(Self {
            _scratch: scratch,
            shared_directory,
            cache,
        })
    }
}

impl StagedImport {
    pub fn install(self) -> Result<AssetId> {
        self.install_with_sources(None)
    }

    pub fn install_with_sources(self, sources: Option<StagedSources>) -> Result<AssetId> {
        ensure!(
            self.root.canonicalize()? == self.root,
            "Project location changed"
        );
        let output = self.root.join(&self.relative);
        require_absent(&output)?;
        let update = self
            .policy
            .as_ref()
            .map(|policy| policy.prepare(&self.root, &self.id))
            .transpose()?
            .flatten();
        if let Some(sources) = &sources {
            sources.check_install(&self.root)?;
        }
        let publish = || self.publish(sources, output);
        match update {
            Some(update) => update.publish(publish),
            None => publish(),
        }
    }

    fn publish(self, sources: Option<StagedSources>, output: PathBuf) -> Result<AssetId> {
        prepare_parent(&self.root, &self.relative, true)?;
        self.install_shared(
            &CookedAssetDir::open(&self.root.join("assets"))?,
            &mut BTreeMap::new(),
        )?;
        let installed_source = sources
            .map(|sources| sources.install(&self.root))
            .transpose()?;
        self.candidate.persist_noclobber(&output).with_context(|| {
            if let Some(path) = installed_source {
                format!(
                    "install {}. Source files were copied to {}",
                    output.display(),
                    path.display()
                )
            } else {
                format!("install {}", output.display())
            }
        })?;
        Ok(self.id)
    }

    pub fn inputs(&self) -> &[(PathBuf, ContentHash)] {
        &self.inputs
    }

    pub fn stage_replacement(
        self,
        directory: &CookedAssetDir,
        path: &Path,
        installed: &mut BTreeMap<AssetId, ContentHash>,
    ) -> Result<()> {
        self.install_shared(directory, installed)?;
        self.candidate
            .persist_noclobber(path)
            .with_context(|| format!("stage {}", path.display()))?;
        Ok(())
    }

    fn install_shared(
        &self,
        destination: &CookedAssetDir,
        installed: &mut BTreeMap<AssetId, ContentHash>,
    ) -> Result<()> {
        if !self.shared.is_empty() {
            let staged = CookedAssetDir::open(&self.shared_directory)?;
            for dependency in &self.shared {
                match installed.entry(dependency.id.clone()) {
                    Entry::Occupied(entry) => ensure!(
                        *entry.get() == dependency.hash,
                        "Conflicting texture contents for {}",
                        dependency.id
                    ),
                    Entry::Vacant(entry) => {
                        let bytes = read_file(&staged.require(&dependency.id)?)?;
                        destination.install_shared_texture(dependency, &bytes)?;
                        entry.insert(dependency.hash);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn stage(
    root: &Path,
    request: ImportRequest,
    progress: &JobProgress,
) -> Result<StagedImport> {
    let root = project_root(root)?;
    let settings = (request.kind == BrowserKind::Mesh)
        .then(|| Project::load(&root))
        .transpose()?;
    stage_from(&root, &root, request, settings.as_ref(), progress)
}

pub(super) fn stage_from(
    root: &Path,
    source_root: &Path,
    mut request: ImportRequest,
    settings: Option<&Project>,
    progress: &JobProgress,
) -> Result<StagedImport> {
    let relative = Path::new("assets").join(request.id.relative_path());
    prepare_parent(root, &relative, false)?;
    require_absent(&root.join(&relative))?;
    let policy = if request.kind == BrowserKind::Mesh {
        let policy = NewMesh::resolve(
            settings.context("Missing import settings")?,
            &request.id,
            request.texture_encoding,
        );
        request.texture_encoding = Some(policy.encoding);
        Some(policy)
    } else {
        None
    };
    let mut staged = cook_from(root, source_root, request, None, progress)?;
    staged.policy = policy;
    ensure!(
        CookedAssetDir::open(&root.join("assets"))?
            .find(&staged.id)?
            .is_none(),
        "Cooked asset {} already exists",
        staged.id
    );
    Ok(staged)
}

pub(super) fn cook(
    root: &Path,
    request: ImportRequest,
    batch: Option<&CookBatch>,
    progress: &JobProgress,
) -> Result<StagedImport> {
    cook_from(root, root, request, batch, progress)
}

fn cook_from(
    root: &Path,
    source_root: &Path,
    request: ImportRequest,
    batch: Option<&CookBatch>,
    progress: &JobProgress,
) -> Result<StagedImport> {
    request.validate()?;
    let relative = Path::new("assets").join(request.id.relative_path());
    let input = source_root.join(&request.source);
    check_regular(&input)?;
    progress.check()?;
    let scratch = tempfile::Builder::new()
        .prefix(".zeph-import-")
        .tempdir_in(root)?;
    let output = scratch.path().join("candidate.zasset");
    let cooker = resolve_cooker(request.cooker.as_deref())?;
    let (kind, command) = request
        .kind
        .import_namespace()
        .expect("validated import kind");
    let batch = batch.filter(|_| kind == AssetKind::Mesh && cooker.is_absolute());
    let mut process = Command::new(&cooker);
    process
        .env_remove(COOK_TEXTURE_CACHE)
        .arg(command)
        .arg(&input)
        .arg(request.id.as_str())
        .arg(&output);
    if request.mesh_lods {
        process.arg("--lods");
    }
    let shared_directory = batch.map_or_else(
        || scratch.path().join("assets"),
        |batch| batch.shared_directory.clone(),
    );
    if kind == AssetKind::Mesh {
        process.arg("--shared-textures").arg(&shared_directory);
        let encoding = request
            .texture_encoding
            .context("Missing mesh texture policy")?;
        if encoding != Encoding::Rgba8 {
            process.arg("--texture-encoding").arg(encoding.argument());
        }
        if let Some(batch) = batch {
            process.env(COOK_TEXTURE_CACHE, &batch.cache);
        }
    }
    run_cooker(&mut process, scratch.path(), progress)?;
    check_regular(&output)?;
    let bytes = read_file(&output)?;
    let asset = Asset::decode(&bytes)?;
    ensure!(
        asset.id == request.id && asset.kind == kind,
        "Cooker returned a different asset"
    );
    let mut shared = Vec::new();
    let has_mapped_materials = match kind {
        AssetKind::Mesh => {
            let mesh = Mesh::decode(&asset)?;
            shared = mesh.shared_texture_dependencies().to_vec();
            if batch.is_none() && !shared.is_empty() {
                let directory = CookedAssetDir::open(&shared_directory)?;
                for dependency in &shared {
                    progress.check()?;
                    directory.load_shared_texture(dependency)?;
                }
            }
            !shared.is_empty()
                || mesh
                    .imported_materials()
                    .is_some_and(|materials| !materials.textures.is_empty())
        }
        AssetKind::Texture => {
            Texture::decode(&asset)?.transcode(false)?;
            false
        }
        AssetKind::Animation => SkinAsset::decode(&asset)?
            .surfaces()
            .and_then(|surfaces| surfaces.materials.as_ref())
            .is_some_and(|materials| !materials.textures.is_empty()),
        AssetKind::Environment => {
            EnvironmentMap::decode(&asset)?;
            false
        }
        AssetKind::Font => {
            FontAsset::decode(&asset)?.atlas.transcode(false)?;
            false
        }
    };
    let is_document = source::is_gltf(&request.source);
    let document_id = source::legacy_id(&asset.id, is_document);
    let dependency_prefix = document_id.strip_suffix("document").unwrap_or("");
    let mut dependencies = asset.dependencies;
    let mut primary = false;
    let document = if is_document {
        let document = read_file(&input)?;
        let paths = source::gltf_paths(&request.source, &document)?;
        Some((zeph_asset::content_hash(&document), paths))
    } else {
        None
    };
    let expected_buffers = document.as_ref().map_or(0, |(_, paths)| {
        paths
            .iter()
            .filter(|(kind, _)| matches!(kind, GltfInput::Buffer(_)))
            .count()
    });
    let mut verified_buffers = 0;
    let mut inputs = Vec::new();
    for dependency in &mut dependencies {
        progress.check()?;
        if dependency.kind == DependencyKind::Asset && shared.contains(dependency) {
            continue;
        }
        ensure!(
            dependency.kind == DependencyKind::Source,
            "Unexpected cooked dependency"
        );
        if dependency.id.as_str() == document_id {
            let current = if let Some((hash, _)) = &document {
                *hash
            } else {
                source::fingerprint(&input, progress)?
            };
            ensure!(
                current == dependency.hash,
                "Source changed while cooking. Retry import."
            );
            primary = true;
            inputs.push((input.clone(), dependency.hash));
            dependency.id = source::path_id(&request.source)?;
        } else {
            let source = dependency
                .id
                .as_str()
                .strip_prefix(dependency_prefix)
                .and_then(GltfInput::from_suffix)
                .context("Unexpected source dependency")?;
            if matches!(source, GltfInput::Buffer(_)) {
                verified_buffers += 1;
            } else {
                ensure!(has_mapped_materials, "Unexpected glTF image dependency");
            }
            let path = document
                .as_ref()
                .and_then(|(_, paths)| paths.iter().find(|(kind, _)| *kind == source))
                .map(|(_, path)| source_root.join(path))
                .context("Source document changed while cooking. Retry import.")?;
            check_regular(&path)?;
            ensure!(
                source::fingerprint(&path, progress)? == dependency.hash,
                "Input {} changed while cooking. Retry import.",
                path.display()
            );
            let relative = source::portable_path(path.strip_prefix(source_root)?)?;
            if let Ok(id) = source::input_path_id(&relative) {
                dependency.id = id;
            }
            inputs.push((path, dependency.hash));
        }
    }
    ensure!(primary, "Cooker did not record the source dependency");
    ensure!(
        verified_buffers == expected_buffers,
        "Cooker did not record every external glTF buffer"
    );
    dependencies.sort_unstable_by(|a, b| a.kind.cmp(&b.kind).then(a.id.cmp(&b.id)));
    ensure!(
        dependencies
            .windows(2)
            .all(|pair| pair[0].kind != pair[1].kind
                || pair[0].id != pair[1].id
                || pair[0].hash == pair[1].hash),
        "A source file changed while cooking. Retry import."
    );
    dependencies.dedup();
    let encoded = encode(
        &asset.id,
        asset.kind,
        asset.schema_version,
        &dependencies,
        asset.payload,
    )?;
    let mut candidate = NamedTempFile::new_in(root)?;
    candidate.write_all(&encoded)?;
    candidate.as_file().sync_all()?;
    progress.advance();
    progress.check()?;
    Ok(StagedImport {
        policy: None,
        root: root.to_owned(),
        relative,
        candidate,
        id: asset.id,
        shared,
        shared_directory,
        _scratch: scratch,
        inputs,
    })
}

pub(super) fn run_cooker(
    process: &mut Command,
    scratch: &Path,
    progress: &JobProgress,
) -> Result<()> {
    let cooker = PathBuf::from(process.get_program());
    let log_path = scratch.join("cook.log");
    let log = File::create(&log_path)?;
    process
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.try_clone()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        process.creation_flags(CREATE_NO_WINDOW);
    }
    let status = progress
        .run_child(process, scratch, || {
            ensure!(
                log.metadata()?.len() <= 65536,
                "Cooker output exceeded the diagnostic limit"
            );
            Ok(())
        })
        .with_context(|| {
            format!(
                "run {} (build zeph-cook or specify its path)",
                cooker.display()
            )
        })?;
    if !status.success() {
        let mut diagnostic = Vec::new();
        File::open(log_path)?
            .take(8192)
            .read_to_end(&mut diagnostic)?;
        anyhow::bail!(
            "Cooker failed ({status}): {}",
            String::from_utf8_lossy(&diagnostic).trim()
        );
    }
    progress.advance();
    progress.check()?;
    Ok(())
}

pub(super) fn resolve_cooker(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        ensure!(
            path.is_file(),
            "Cooker executable {} is missing",
            path.display()
        );
        return Ok(path.to_owned());
    }
    let executable = format!("zeph-cook{}", std::env::consts::EXE_SUFFIX);
    let adjacent = std::env::current_exe()?.with_file_name(&executable);
    Ok(if adjacent.is_file() {
        adjacent
    } else {
        PathBuf::from(executable)
    })
}

pub(super) fn prepare_parent(root: &Path, relative: &Path, create: bool) -> Result<()> {
    let mut path = root.to_owned();
    for part in relative
        .parent()
        .context("missing output directory")?
        .components()
    {
        path.push(part);
        match path.symlink_metadata() {
            Ok(metadata) => ensure!(
                metadata.is_dir() && path.canonicalize()? == path,
                "Asset directory {} points outside its recorded path",
                path.display()
            ),
            Err(error) if error.kind() == ErrorKind::NotFound && create => {
                match fs::create_dir(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                        ensure!(
                            path.symlink_metadata()?.is_dir() && path.canonicalize()? == path,
                            "Asset directory {} points outside its recorded path",
                            path.display()
                        );
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
