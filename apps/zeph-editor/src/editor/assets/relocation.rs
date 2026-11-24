use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use zeph_asset::{
    Asset, AssetId, ContentHash, CookedAssetDir, RuntimeAssetDir, read_file, validate_runtime_path,
};

use super::{
    import::prepare_parent,
    index::{IndexedFile, Stamp},
    jobs::{JobProgress, check_regular, project_root, require_absent},
    runtime_move,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::editor) struct MoveRequest {
    pub id: AssetId,
    pub destination: PathBuf,
}

impl MoveRequest {
    pub fn validate(&self) -> Result<()> {
        if self.is_cooked() {
            validate_cooked_destination(&self.destination)
        } else {
            validate_runtime_path(&self.id, runtime_name(&self.destination)?)
        }
    }

    pub fn is_cooked(&self) -> bool {
        self.destination
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zasset"))
    }
}

pub(super) fn runtime_name(destination: &Path) -> Result<&str> {
    destination
        .to_str()
        .filter(|path| path.len() <= 1024)
        .and_then(|path| path.strip_prefix("assets/"))
        .context("Use a project-relative asset path under assets/ with forward slashes")
}

pub(super) struct StagedMove {
    root: PathBuf,
    source: PathBuf,
    destination: PathBuf,
    stamp: Stamp,
    id: AssetId,
    cooked: bool,
}

impl StagedMove {
    pub fn install(self) -> Result<(AssetId, PathBuf, Option<String>)> {
        ensure!(
            self.root.canonicalize()? == self.root,
            "Project location changed"
        );
        let warning = if self.cooked {
            check_stamp(&self.source, self.stamp)?;
            prepare_parent(&self.root, &self.destination, true)?;
            let output = self.root.join(&self.destination);
            zeph_fs::rename_no_replace(&self.source, &output).with_context(|| {
                format!("move {} to {}", self.source.display(), output.display())
            })?;
            None
        } else {
            runtime_move::install(
                &self.root,
                &self.id,
                &self.source,
                &self.destination,
                self.stamp,
            )?
        };
        Ok((self.id, self.destination, warning))
    }
}

pub(super) fn stage(
    root: &Path,
    path: &Path,
    hash: ContentHash,
    request: MoveRequest,
    progress: &JobProgress,
) -> Result<StagedMove> {
    let root = project_root(root)?;
    let directory = CookedAssetDir::open(&root.join("assets"))?;
    let source = directory.require(&request.id)?;
    ensure!(
        source == root.join(path),
        "Cooked file location changed. Refresh the browser."
    );
    prepare_parent(&root, &request.destination, false)?;
    require_absent(&root.join(&request.destination))?;
    let relative = request
        .destination
        .strip_prefix("assets")?
        .with_extension("");
    let possible_id = relative
        .to_str()
        .context("Asset destination must be UTF-8")?
        .replace('\\', "/");
    let possible_id = if cfg!(windows) {
        possible_id.to_ascii_lowercase()
    } else {
        possible_id
    };
    if let Ok(other) = AssetId::parse(possible_id)
        && other != request.id
    {
        ensure!(
            directory.find(&other)?.is_none(),
            "Destination is reserved for cooked asset {other}"
        );
    }
    let stamp = Stamp::new(&source.metadata()?);
    let bytes = read_file(&source)?;
    progress.check()?;
    let asset = Asset::decode(&bytes)?;
    ensure!(
        asset.id == request.id && asset.hash == hash && stamp == Stamp::new(&source.metadata()?),
        "Cooked file changed during the move. Refresh the browser."
    );
    progress.advance();
    Ok(StagedMove {
        root,
        source,
        destination: request.destination,
        stamp,
        id: request.id,
        cooked: true,
    })
}

pub(super) fn stage_runtime(
    root: &Path,
    file: &IndexedFile,
    request: MoveRequest,
    progress: &JobProgress,
) -> Result<StagedMove> {
    let root = project_root(root)?;
    let directory = RuntimeAssetDir::open(&root.join("assets"))?;
    let source = directory.require(&request.id)?;
    ensure!(
        source == root.join(&file.path),
        "Runtime file location changed. Refresh the browser."
    );
    directory.validate_destination(&request.id, runtime_name(&request.destination)?)?;
    require_absent(&root.join(&request.destination))?;
    check_stamp(&source, file.stamp)?;
    if let Some(hash) = file.hash {
        let bytes = zeph_render::read_runtime_ui_asset(&root, &request.id)?;
        ensure!(
            zeph_asset::content_hash(&bytes) == hash,
            "Runtime file content changed"
        );
    }
    progress.check()?;
    progress.advance();
    Ok(StagedMove {
        root,
        source,
        destination: request.destination,
        stamp: file.stamp,
        id: request.id,
        cooked: false,
    })
}

pub(super) fn check_stamp(path: &Path, stamp: Stamp) -> Result<()> {
    check_regular(path)?;
    ensure!(
        stamp == Stamp::new(&path.metadata()?),
        "Asset file changed during the move. Refresh the browser."
    );
    Ok(())
}

fn validate_cooked_destination(path: &Path) -> Result<()> {
    let value = path.to_str().context("Asset destination must be UTF-8")?;
    ensure!(
        value.len() <= 1024
            && value.starts_with("assets/")
            && !value.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            && !value.chars().any(char::is_control)
            && value
                .split('/')
                .all(|part| !part.is_empty() && !part.ends_with(['.', ' ']))
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zasset")),
        "Use an unused project-relative .zasset path under assets/ with forward slashes"
    );
    Ok(())
}
