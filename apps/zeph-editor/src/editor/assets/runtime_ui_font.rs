use std::{
    io::{ErrorKind, Write},
    path::Path,
    sync::LazyLock,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{Asset, AssetId, ContentHash, CookedAssetDir};

use super::{
    AssetBrowser,
    import::prepare_parent,
    jobs::{JobKind, project_root},
    watch::Changes,
};

pub(in crate::editor) const STARTER_FONT: &str = "texture/shaped-ui-font";

// Keep the embedded atlas in one compiled allocation across editor consumers.
#[inline(never)]
pub(in crate::editor) fn starter_font_atlas() -> &'static [u8] {
    static ATLAS: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../projects/showcase/assets/texture/shaped-ui-font.zasset"
    ));
    ATLAS
}

pub(super) fn is_bundled_atlas(id: Option<&AssetId>, hash: Option<ContentHash>) -> bool {
    static ATLAS_HASH: LazyLock<ContentHash> = LazyLock::new(|| {
        Asset::decode(starter_font_atlas())
            .expect("bundled HUD atlas")
            .hash
    });
    id.is_some_and(|id| id.as_str() == STARTER_FONT) && hash == Some(*ATLAS_HASH)
}

impl AssetBrowser {
    pub(in crate::editor) fn ensure_starter_font(
        &mut self,
        project: &Path,
        font: &AssetId,
    ) -> Result<()> {
        if font.as_str() != STARTER_FONT {
            return Ok(());
        }
        let root = project_root(&self.root)?;
        ensure!(root == project, "Project location changed");
        if CookedAssetDir::open(&root.join("assets"))?
            .find(font)?
            .is_some()
        {
            return Ok(());
        }
        ensure!(
            self.job
                .as_ref()
                .is_none_or(|job| matches!(job.kind, JobKind::Scan | JobKind::Thumbnail)),
            "Wait for the current asset job to finish"
        );

        let relative = Path::new("assets").join(font.relative_path());
        prepare_parent(&root, &relative, true)?;
        let destination = root.join(&relative);
        let mut file = tempfile::NamedTempFile::new_in(destination.parent().expect("font parent"))?;
        file.write_all(starter_font_atlas())?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(&destination) {
            Ok(_) => {}
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => return Ok(()),
            Err(error) => return Err(error).with_context(|| format!("Install {font}")),
        }
        if let Some(signal) = &self.signal {
            signal.queue(Changes::rearm_assets());
        } else if let Err(error) = self.refresh() {
            self.watch_warning = Some(format!("Font installed. Refresh assets: {error:#}"));
        }
        Ok(())
    }
}
