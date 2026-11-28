use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use super::{Editor, ModuleName, scaffold};

impl Editor {
    pub(in crate::editor) fn open_project_rust_script(
        &mut self,
        name: &str,
        create: bool,
    ) -> Result<AssetId> {
        let root = self
            .document
            .as_ref()
            .context("Open a project first")?
            .project_root_identity();
        let name = ModuleName::parse(name.trim())?;
        let asset = AssetId::parse(format!("plugin/{}", name.as_str()))?;
        if create {
            ensure!(
                !self.assets.rust_plugin_destination(&asset)?.exists(),
                "A compiled plugin already uses {asset}"
            );
            scaffold(root, &name)?;
        }
        self.script_editor.open(&self.assets, asset.clone())?;
        Ok(asset)
    }
}
