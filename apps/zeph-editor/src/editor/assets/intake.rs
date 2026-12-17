mod drop_ui;
mod names;
mod placement;
pub(in crate::editor) use drop_ui::file_drop_target;
#[cfg(target_os = "linux")]
pub(in crate::editor) use drop_ui::{
    WaylandFileDrops, capture_x11_file_drop, invalidate_wayland_file_drops,
};
#[cfg(test)]
pub(in crate::editor) use placement::IntakeDisposition;
pub(in crate::editor) use placement::{
    ImportDestination, ImportPlacement, PlacementIntake, is_model_source, is_texture_source,
};

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use tempfile::TempDir;
use zeph_asset::{AssetId, ContentHash, MAX_FILE_BYTES, content_hash, read_file};

use names::{Destination, Names, ReusedAsset};

use super::{
    BrowserKind, ImportRequest,
    import::{self, StagedImport},
    jobs::{JobProgress, project_root, require_absent},
    source, source_import, texture_policy,
};

pub(super) const MAX_DROPPED_FILES: usize = 64;

pub(super) struct StagedSources {
    staging: TempDir,
    bundle: PathBuf,
}

impl StagedSources {
    pub fn check_install(&self, root: &Path) -> Result<()> {
        import::prepare_parent(root, &self.bundle, false)?;
        require_absent(&root.join(&self.bundle))
    }

    pub fn install(self, root: &Path) -> Result<PathBuf> {
        let output = root.join(&self.bundle);
        import::prepare_parent(root, &self.bundle, true)?;
        zeph_fs::install_directory(&self.staging.path().join(&self.bundle), &output)
            .with_context(|| format!("install source bundle {}", output.display()))?;
        Ok(self.bundle)
    }
}

pub(super) struct StagedIntake {
    root: PathBuf,
    imports: Vec<(PathBuf, StagedImport, StagedSources)>,
    reused: Vec<(PathBuf, ReusedAsset)>,
    sources: Vec<source_import::Import>,
    report: IntakeReport,
}

#[derive(Default, Serialize)]
pub(super) struct IntakeReport {
    pub imported: Vec<AssetId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reused: Vec<AssetId>,
    pub errors: Vec<String>,
    #[serde(skip)]
    reused_path: Option<PathBuf>,
    #[serde(skip)]
    pub(super) opened_sources: usize,
    #[serde(skip)]
    pub(super) source_files: source_import::Completed,
}

impl StagedIntake {
    pub fn install(self) -> IntakeReport {
        let Self {
            root,
            imports,
            reused,
            sources: script_sources,
            mut report,
        } = self;
        for (path, asset, sources) in imports {
            match asset.install_with_sources(Some(sources)) {
                Ok(id) => report.imported.push(id),
                Err(error) => report.error(&path, error),
            }
        }
        for (path, reused) in reused {
            match reused.accept(&root) {
                Ok((id, cooked)) => {
                    if !report.reused.contains(&id) {
                        report.reused.push(id);
                    }
                    report.reused_path = Some(cooked);
                }
                Err(error) => report.error(&path, error),
            }
        }
        for source in script_sources {
            match source {
                source_import::Import::File(prepared) => {
                    let input = prepared.input.clone();
                    match prepared.install(&root) {
                        Ok((file, path)) => {
                            if !report.source_files.files.contains(&file) {
                                report.source_files.files.push(file);
                                report.opened_sources += 1;
                            }
                            report.reused_path = Some(path);
                        }
                        Err(error) => report.source_error(&input, error),
                    }
                }
                #[cfg(feature = "wasm")]
                source_import::Import::Rust(import) => report.source_files.rust.push(import),
            }
        }
        report
    }
}

impl IntakeReport {
    fn error(&mut self, path: &Path, error: anyhow::Error) {
        self.errors.push(format!("{}: {error:#}", path.display()));
    }

    fn source_error(&mut self, path: &Path, error: anyhow::Error) {
        let message = format!("{}: {error:#}", path.display());
        self.errors.push(message.clone());
        self.source_files.errors.push(message);
    }

    pub fn selection_path(&self) -> Option<PathBuf> {
        self.imported.last().map_or_else(
            || self.reused_path.clone(),
            |id| Some(Path::new("assets").join(id.relative_path())),
        )
    }
}

#[derive(Default)]
pub(super) struct Options {
    pub cooker: Option<PathBuf>,
    pub ask: bool,
    pub texture_encoding: Option<texture_policy::Encoding>,
    pub settings: Option<texture_policy::Project>,
}

pub(super) fn stage(
    project: &Path,
    paths: Vec<PathBuf>,
    mut options: Options,
    progress: &JobProgress,
) -> Result<StagedIntake> {
    let root = project_root(project)?;
    let mut names = Names::new(&root)?;
    let mut plans = Vec::new();
    let mut sidecars = HashSet::new();
    let mut seen = HashSet::new();
    let mut source_stage = None;
    let mut staged = StagedIntake {
        root: root.clone(),
        imports: Vec::new(),
        reused: Vec::new(),
        sources: Vec::new(),
        report: IntakeReport::default(),
    };
    for path in paths {
        progress.check()?;
        let canonical = canonical_drop(&path).map_err(missing_drop_source);
        if !seen.insert(canonical.as_ref().unwrap_or(&path).clone()) {
            continue;
        }
        if source_import::is_source(&path) {
            let result = canonical.and_then(|canonical| {
                if source_stage.is_none() {
                    source_stage = Some(source_import::Stage::new(&root)?);
                }
                source_stage
                    .as_mut()
                    .expect("source stage")
                    .prepare(&root, &canonical)
            });
            match result {
                Ok(source) => staged.sources.push(source),
                Err(error) => staged.report.source_error(&path, error),
            }
            continue;
        }
        let plan = canonical
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error:#}"))
            .and_then(|path| Plan::new(path));
        if let Ok(plan) = &plan {
            sidecars.extend(plan.dependencies.iter().map(|(_, path)| path.clone()));
        }
        plans.push((path, canonical.ok(), plan));
    }
    let mut bytes_remaining = 4 * MAX_FILE_BYTES;
    let mut fingerprint_bytes = 4 * MAX_FILE_BYTES;
    for (path, canonical, plan) in plans {
        progress.check()?;
        if canonical
            .as_ref()
            .is_some_and(|path| sidecars.contains(path))
        {
            continue;
        }
        match plan.and_then(
            |plan| match names.choose(&plan, &mut fingerprint_bytes, progress)? {
                Destination::Import(id, bundle) => {
                    if plan.kind == BrowserKind::Mesh && options.settings.is_none() {
                        let settings = texture_policy::Project::load(&root)?;
                        if options.ask {
                            options.texture_encoding = texture_policy::ask(
                                &settings,
                                &path,
                                options.texture_encoding,
                                progress,
                            )?;
                        }
                        options.settings = Some(settings);
                    }
                    let staged = plan.stage(
                        &root,
                        id.clone(),
                        bundle,
                        &options,
                        &mut bytes_remaining,
                        progress,
                    )?;
                    names.reserve(id);
                    Ok(Some(staged))
                }
                Destination::Reuse(existing) => {
                    staged.reused.push((path.clone(), existing));
                    Ok(None)
                }
            },
        ) {
            Ok(Some((asset, sources))) => staged.imports.push((path, asset, sources)),
            Ok(None) => {}
            Err(error) => staged.report.error(&path, error),
        }
    }
    progress.check()?;
    Ok(staged)
}

struct Plan {
    path: PathBuf,
    kind: BrowserKind,
    document_hash: Option<ContentHash>,
    gltf_inputs: Vec<(source::GltfInput, PathBuf)>,
    dependencies: Vec<(PathBuf, PathBuf)>,
}

impl Plan {
    fn new(path: &Path) -> Result<Self> {
        let mut kind = BrowserKind::import_kind(path).context(
            "Choose a glTF or GLB model, PNG, JPEG or KTX2 texture, animation JSON, HDR panorama, or font",
        )?;
        let directory = path.parent().context("missing dropped file directory")?;
        let filename = path.file_name().context("missing dropped file name")?;
        let mut document_hash = None;
        let mut dependencies = Vec::new();
        let mut gltf_inputs = Vec::new();
        if source::is_gltf(path) {
            let document = read_file(path).map_err(missing_drop_source)?;
            let (detected_kind, inputs) = source::intake_gltf(Path::new(filename), &document)?;
            kind = detected_kind;
            document_hash = Some(content_hash(&document));
            gltf_inputs = inputs;
            let mut relative_paths = HashSet::new();
            for (input, relative) in &gltf_inputs {
                ensure!(
                    relative != Path::new(filename),
                    "glTF {input} references the document itself"
                );
                if relative_paths.insert(relative.clone()) {
                    let external = regular_inside(directory, relative)
                        .with_context(|| format!("glTF {input} {}", relative.display()))
                        .map_err(missing_drop_source)?;
                    dependencies.push((relative.clone(), external));
                }
            }
        }
        Ok(Self {
            path: path.to_owned(),
            kind,
            document_hash,
            gltf_inputs,
            dependencies,
        })
    }

    fn stage(
        self,
        root: &Path,
        id: AssetId,
        bundle: PathBuf,
        options: &Options,
        bytes_remaining: &mut usize,
        progress: &JobProgress,
    ) -> Result<(StagedImport, StagedSources)> {
        let name = self.path.file_name().context("missing dropped file name")?;
        let request = ImportRequest {
            kind: self.kind,
            source: source::portable_path(&bundle.join(name))?,
            id,
            cooker: options.cooker.clone(),
            mesh_lods: false,
            texture_encoding: options
                .texture_encoding
                .filter(|_| self.kind == BrowserKind::Mesh),
        };
        request.validate()?;
        let staging = tempfile::Builder::new()
            .prefix(".zeph-intake-")
            .tempdir_in(root)?;
        let input = staging.path().join(&request.source);
        copy(&self.path, &input, bytes_remaining, progress).map_err(missing_drop_source)?;
        if let Some(expected) = self.document_hash {
            ensure!(
                source::fingerprint(&input, progress)? == expected,
                "The glTF document changed while copying. Drop it again."
            );
        }
        for (relative, external) in self.dependencies {
            let destination = source::portable_path(&bundle.join(relative))?;
            copy(
                &external,
                &staging.path().join(destination),
                bytes_remaining,
                progress,
            )
            .map_err(missing_drop_source)?;
        }
        let asset = import::stage_from(
            root,
            staging.path(),
            request,
            options.settings.as_ref(),
            progress,
        )?;
        Ok((asset, StagedSources { staging, bundle }))
    }
}

fn regular_inside(root: &Path, relative: &Path) -> Result<PathBuf> {
    let path = root.join(relative);
    ensure!(
        path.symlink_metadata()?.is_file(),
        "{} is not a regular file",
        path.display()
    );
    let path = path.canonicalize()?;
    ensure!(
        path.starts_with(root),
        "{} resolves outside the dropped file directory",
        relative.display()
    );
    Ok(path)
}

fn canonical_drop(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "The dropped file path must be absolute");
    let directory = path
        .parent()
        .context("missing dropped file directory")?
        .canonicalize()?;
    let filename = path.file_name().context("missing dropped file name")?;
    regular_inside(&directory, Path::new(filename))
}

fn missing_drop_source(error: anyhow::Error) -> anyhow::Error {
    if error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|err| err.kind() == ErrorKind::NotFound)
    {
        error.context("A source file could not be found. If it came from a ZIP, extract it to a folder and drop it again. Keep glTF buffers and textures with the model")
    } else {
        error
    }
}

fn copy(
    path: &Path,
    destination: &Path,
    bytes_remaining: &mut usize,
    progress: &JobProgress,
) -> Result<()> {
    let mut copy_file = || -> Result<()> {
        super::jobs::check_regular(path)?;
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= MAX_FILE_BYTES as u64,
            "invalid source file or size"
        );
        fs::create_dir_all(destination.parent().context("missing source directory")?)?;
        let mut output = File::create_new(destination)?;
        let mut buffer = [0; 65536];
        let mut file_remaining = MAX_FILE_BYTES;
        loop {
            progress.check()?;
            let count = file.read(&mut buffer)?;
            if count == 0 {
                let after = file.metadata()?;
                ensure!(
                    meta.len() == after.len() && meta.modified().ok() == after.modified().ok(),
                    "Source changed while copying. Drop it again."
                );
                output.sync_all()?;
                progress.advance();
                return Ok(());
            }
            file_remaining = file_remaining
                .checked_sub(count)
                .context("source file exceeds the asset size limit")?;
            *bytes_remaining = bytes_remaining
                .checked_sub(count)
                .context("dropped sources exceed the copy size limit")?;
            output.write_all(&buffer[..count])?;
        }
    };
    copy_file().with_context(|| format!("copy {}", path.display()))
}
