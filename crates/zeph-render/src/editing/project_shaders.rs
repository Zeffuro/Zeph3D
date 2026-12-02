use std::{fs, io::Write, path::Path};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, RuntimeAssetDir};

use crate::project_shaders::{STARTER, read_source};

use super::EditSession;

impl EditSession {
    pub fn load_project_shader(&mut self, root: &Path, id: &AssetId) -> Result<()> {
        let assets = RuntimeAssetDir::open(&root.join("assets"))?;
        let source = read_source(&assets, id)?;
        let path = assets.require(id)?;
        let shader = self.project.prepare_project_shader(id, &path, &source)?;
        self.project.install_project_shader(id.clone(), shader);
        Ok(())
    }

    pub fn save_project_shader(
        &mut self,
        root: &Path,
        id: &AssetId,
        expected: &str,
        source: &str,
    ) -> Result<()> {
        let assets = RuntimeAssetDir::open(&root.join("assets"))?;
        let path = assets.require(id)?;
        ensure!(
            read_source(&assets, id)? == expected,
            "The file changed on disk. Reload it before applying your edit."
        );
        let shader = self.project.prepare_project_shader(id, &path, source)?;
        if expected != source {
            let mut file =
                tempfile::NamedTempFile::new_in(path.parent().context("shader directory")?)?;
            file.write_all(source.as_bytes())?;
            file.as_file().sync_all()?;
            ensure!(
                read_source(&assets, id)? == expected,
                "The file changed while saving. Reload and retry."
            );
            file.persist(&path)
                .with_context(|| format!("save {}", path.display()))?;
        }
        self.project.install_project_shader(id.clone(), shader);
        Ok(())
    }

    pub fn create_project_shader(&mut self, root: &Path, name: &str) -> Result<AssetId> {
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "Use letters, numbers, hyphens or underscores for the shader name."
        );
        let id = AssetId::parse(format!("shader/{name}"))?;
        let asset_root = root.join("assets");
        let assets = RuntimeAssetDir::open(&asset_root)?;
        let relative = assets.relative_path(&id)?;
        assets.validate_destination(&id, &relative)?;
        let path = asset_root.join(relative.as_ref());
        let shader = self.project.prepare_project_shader(&id, &path, STARTER)?;
        let parent = path.parent().context("shader directory")?;
        fs::create_dir_all(parent)?;
        assets.validate_destination(&id, &relative)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(STARTER.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&path)
            .with_context(|| format!("create {}", path.display()))?;
        self.project.install_project_shader(id.clone(), shader);
        Ok(id)
    }
}
