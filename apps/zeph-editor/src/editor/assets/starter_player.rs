use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, AssetKind, CookedAssetDir};

use super::{
    AssetBrowser,
    import::prepare_parent,
    jobs::{JobKind, project_root},
    watch::Changes,
};

mod skin;

impl AssetBrowser {
    pub(in crate::editor) fn ensure_starter_player(&mut self, project: &Path) -> Result<AssetId> {
        let root = project_root(&self.root)?;
        ensure!(root == project, "Project location changed");
        ensure!(
            self.job
                .as_ref()
                .is_none_or(|job| matches!(job.kind, JobKind::Scan | JobKind::Thumbnail)),
            "Wait for the current asset job to finish"
        );

        let directory = CookedAssetDir::open(&root.join("assets"))?;
        let skin = skin::build()?;
        let payload = skin.encode_payload();
        let mut suffix = 1;
        loop {
            let name = if suffix == 1 {
                "anim/starter-player".to_owned()
            } else {
                format!("anim/starter-player-{suffix}")
            };
            let id = AssetId::parse(name)?;
            let encoded = zeph_asset::encode(
                &id,
                AssetKind::Animation,
                skin.schema_version(),
                &[],
                &payload,
            )?;
            if let Some(path) = directory.find(&id)? {
                if fs::metadata(&path)?.len() == encoded.len() as u64
                    && zeph_asset::read_file(&path)? == encoded
                {
                    return Ok(id);
                }
                suffix += 1;
                continue;
            }
            let relative = Path::new("assets").join(id.relative_path());
            prepare_parent(&root, &relative, true)?;
            let destination = root.join(relative);
            let mut file = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
            file.write_all(&encoded)?;
            file.as_file().sync_all()?;
            match file.persist_noclobber(&destination) {
                Ok(_) => {}
                Err(error) if error.error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error).with_context(|| format!("Install {id}")),
            }
            if let Some(signal) = &self.signal {
                signal.queue(Changes::rearm_assets());
            } else if let Err(error) = self.refresh() {
                self.watch_warning =
                    Some(format!("Player model installed. Refresh assets: {error:#}"));
            }
            return Ok(id);
        }
    }
}
