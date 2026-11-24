use std::{fs, path::Path, time::SystemTime};

use anyhow::{Context, Result, ensure};
use zeph_asset::read_file;

use super::{MANIFEST, player_name, project_file};

#[derive(PartialEq, Eq)]
pub(super) struct ExistingPackage {
    manifest: blake3::Hash,
    directory_modified: Option<SystemTime>,
    player_modified: Option<SystemTime>,
    player_bytes: u64,
}

impl ExistingPackage {
    pub fn inspect(path: &Path) -> Result<Self> {
        let directory = fs::symlink_metadata(path).context("inspect previous package")?;
        ensure!(
            directory.is_dir() && path.canonicalize()? == path,
            "replacement requires an ordinary package directory"
        );
        let manifest = read_file(&project_file(path, Path::new(MANIFEST))?)
            .context("read previous package manifest")?;
        let player = project_file(path, Path::new(&player_name()))?.metadata()?;
        project_file(path, Path::new("Font Notices.txt"))?;
        Ok(Self {
            manifest: blake3::hash(&manifest),
            directory_modified: directory.modified().ok(),
            player_modified: player.modified().ok(),
            player_bytes: player.len(),
        })
    }

    pub fn verify(&self, path: &Path) -> Result<()> {
        ensure!(
            Self::inspect(path).context("verify previous package before replacement")? == *self,
            "output package changed while staging, retry replacement with the current package"
        );
        Ok(())
    }
}
