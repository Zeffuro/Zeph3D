mod drop_ui;
mod placement;
pub(in crate::editor) use drop_ui::file_drop_target;
#[cfg(target_os = "linux")]
pub(in crate::editor) use drop_ui::{
    WaylandFileDrops, capture_x11_file_drop, invalidate_wayland_file_drops,
};
pub(in crate::editor) use placement::{
    ImportDestination, ImportPlacement, is_model_source, is_texture_source,
};

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use tempfile::TempDir;
use zeph_asset::{AssetId, ContentHash, MAX_FILE_BYTES, content_hash, read_file};

use super::{
    BrowserKind, ImportRequest,
    import::{self, StagedImport},
    jobs::{JobProgress, project_root, require_absent},
    source,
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
    imports: Vec<(PathBuf, StagedImport, StagedSources)>,
    report: IntakeReport,
}

#[derive(Default, Serialize)]
pub(super) struct IntakeReport {
    pub imported: Vec<AssetId>,
    pub errors: Vec<String>,
}

impl StagedIntake {
    pub fn install(self) -> IntakeReport {
        let Self {
            imports,
            mut report,
        } = self;
        for (path, asset, sources) in imports {
            match asset.install_with_sources(Some(sources)) {
                Ok(id) => report.imported.push(id),
                Err(error) => report.error(&path, error),
            }
        }
        report
    }
}

impl IntakeReport {
    fn error(&mut self, path: &Path, error: anyhow::Error) {
        self.errors.push(format!("{}: {error:#}", path.display()));
    }
}

pub(super) fn stage(
    project: &Path,
    paths: Vec<PathBuf>,
    cooker: Option<PathBuf>,
    progress: &JobProgress,
) -> Result<StagedIntake> {
    let root = project_root(project)?;
    let mut plans = Vec::new();
    let mut sidecars = HashSet::new();
    let mut seen = HashSet::new();
    for path in paths {
        progress.check()?;
        let canonical = canonical_drop(&path);
        if !seen.insert(canonical.as_ref().unwrap_or(&path).clone()) {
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
    let mut staged = StagedIntake {
        imports: Vec::new(),
        report: IntakeReport::default(),
    };
    let mut bytes_remaining = 4 * MAX_FILE_BYTES;
    for (path, canonical, plan) in plans {
        progress.check()?;
        if canonical
            .as_ref()
            .is_some_and(|path| sidecars.contains(path))
        {
            continue;
        }
        match plan
            .and_then(|plan| plan.stage(&root, cooker.clone(), &mut bytes_remaining, progress))
        {
            Ok((asset, sources)) => staged.imports.push((path, asset, sources)),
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
        if source::is_gltf(path) {
            let document = read_file(path)?;
            let (detected_kind, inputs) = source::intake_gltf(Path::new(filename), &document)?;
            kind = detected_kind;
            document_hash = Some(content_hash(&document));
            let mut relative_paths = HashSet::new();
            for (input, relative) in inputs {
                ensure!(
                    relative != Path::new(filename),
                    "glTF {input} references the document itself"
                );
                if relative_paths.insert(relative.clone()) {
                    let external = regular_inside(directory, &relative)
                        .with_context(|| format!("glTF {input} {}", relative.display()))?;
                    dependencies.push((relative, external));
                }
            }
        }
        Ok(Self {
            path: path.to_owned(),
            kind,
            document_hash,
            dependencies,
        })
    }

    fn stage(
        self,
        root: &Path,
        cooker: Option<PathBuf>,
        bytes_remaining: &mut usize,
        progress: &JobProgress,
    ) -> Result<(StagedImport, StagedSources)> {
        let name = self.path.file_name().context("missing dropped file name")?;
        let id = source::suggest_asset_id(&self.path, self.kind)?;
        let bundle = Path::new("source/imported").join(id.as_str());
        import::prepare_parent(root, &bundle, false)?;
        require_absent(&root.join(&bundle))?;
        let request = ImportRequest {
            kind: self.kind,
            source: source::portable_path(&bundle.join(name))?,
            id,
            cooker,
            mesh_lods: false,
        };
        request.validate()?;
        let staging = tempfile::Builder::new()
            .prefix(".zeph-intake-")
            .tempdir_in(root)?;
        let input = staging.path().join(&request.source);
        copy(&self.path, &input, bytes_remaining, progress)?;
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
            )?;
        }
        let asset = import::stage_from(root, staging.path(), request, progress)?;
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
