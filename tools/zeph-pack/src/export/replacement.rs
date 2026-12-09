use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::read_file;

use super::{MANIFEST, is_link, project_file};

#[derive(PartialEq, Eq)]
pub(super) struct ExistingPackage {
    manifest: blake3::Hash,
    directory_modified: Option<SystemTime>,
    player_modified: Option<SystemTime>,
    player_bytes: u64,
}

impl ExistingPackage {
    pub fn check_for(path: &Path, player_name: &str) -> Result<()> {
        Self::package_files(path, player_name).map(drop)
    }

    fn package_files(
        path: &Path,
        player_name: &str,
    ) -> Result<(PathBuf, fs::Metadata, fs::Metadata)> {
        let directory = fs::symlink_metadata(path).context("inspect previous package")?;
        ensure!(
            directory.is_dir() && !is_link(&directory) && path.canonicalize()? == path,
            "replacement requires an ordinary package directory"
        );
        let manifest = project_file(path, Path::new(MANIFEST))?;
        let player = project_file(path, Path::new(player_name))?.metadata()?;
        project_file(path, Path::new("Font Notices.txt"))?;
        Ok((manifest, directory, player))
    }

    pub fn inspect_for(path: &Path, player_name: &str) -> Result<Self> {
        let (manifest, directory, player) = Self::package_files(path, player_name)?;
        let manifest = read_file(&manifest).context("read previous package manifest")?;
        Ok(Self {
            manifest: blake3::hash(&manifest),
            directory_modified: directory.modified().ok(),
            player_modified: player.modified().ok(),
            player_bytes: player.len(),
        })
    }

    pub fn verify_for(&self, path: &Path, player_name: &str) -> Result<()> {
        ensure!(
            Self::inspect_for(path, player_name)
                .context("verify previous package before replacement")?
                == *self,
            "output package changed while staging, retry replacement with the current package"
        );
        Ok(())
    }
}
