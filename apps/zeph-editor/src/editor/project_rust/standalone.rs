use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use super::{Editor, ModuleName, build::scaffold_source, scaffold};

impl Editor {
    pub(in crate::editor) fn import_project_rust_entry(
        &mut self,
        name: &str,
        source: &str,
    ) -> Result<AssetId> {
        self.ensure_editing()?;
        ensure!(
            self.can_create_rust_module(),
            "Finish the current edit or Rust build"
        );
        let root = self
            .document
            .as_ref()
            .context("Open a project first")?
            .project_root_identity();
        let name = ModuleName::parse(name.trim())?;
        let asset = AssetId::parse(format!("plugin/{}", name.as_str()))?;
        if super::source_path(root, &asset)
            .and_then(|path| super::sources::read_source(&path))
            .is_ok_and(|existing| existing == source)
        {
            self.script_editor.open(&self.assets, asset.clone())?;
            return Ok(asset);
        }
        ensure!(
            !self.assets.rust_plugin_destination(&asset)?.exists(),
            "A compiled plugin already uses {asset}"
        );
        scaffold_source(root, &name, source)?;
        self.script_editor.open(&self.assets, asset.clone())?;
        Ok(asset)
    }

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
