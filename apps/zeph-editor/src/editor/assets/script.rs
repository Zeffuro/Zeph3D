use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, MAX_SCRIPT_SOURCE_BYTES, RuntimeAssetDir, runtime_relative_path};

use super::{
    AssetBrowser,
    import::prepare_parent,
    jobs::{project_root, require_absent},
    runtime_move::lock_asset_updates,
    watch::Changes,
};

const STARTER: &str = r#"--!strict
-- Play to move this entity along X. Speed sets the peak speed in units per second.
-- Actor positions are read-only. Return a move to change position.
type Actor = { id: number, x: number, y: number, z: number }

return function(tick: number, actors: {Actor}, speed: number): {{number}}
    local actor = actors[1]
    return {{actor.id, actor.x + math.cos(tick / 30) * speed / 60, actor.y, actor.z}}
end
"#;

impl AssetBrowser {
    pub(in crate::editor) fn source_project_root(&self) -> &Path {
        &self.root
    }

    pub(in crate::editor) fn save_shader(
        &self,
        session: &mut zeph_render::editing::EditSession,
        id: &AssetId,
        path: &Path,
        expected: &str,
        source: &str,
    ) -> Result<()> {
        let root = project_root(&self.root)?;
        let directory = root.join("assets");
        let _lock = lock_asset_updates(&directory)?;
        ensure!(
            RuntimeAssetDir::open(&directory)?.require(id)? == path,
            "Shader moved on disk. Reload its current location before saving."
        );
        session.save_project_shader(&root, id, expected, source)
    }

    pub(in crate::editor) fn script_revision(&self) -> (u64, u64) {
        (self.scan_generation, self.script_save_generation)
    }

    pub(in crate::editor) fn scripts(&self) -> &Arc<[AssetId]> {
        &self.index.scripts
    }

    pub(in crate::editor) fn create_script(&mut self, name: &str) -> Result<AssetId> {
        let (id, path) = write_starter(&self.root, name)?;
        self.notify_created_source(Changes::source(&path));
        Ok(id)
    }

    pub(in crate::editor) fn create_shader(
        &mut self,
        session: &mut zeph_render::editing::EditSession,
        name: &str,
    ) -> Result<AssetId> {
        let id = session.create_project_shader(&self.root, name)?;
        self.notify_created_source(Changes::rearm_assets());
        Ok(id)
    }

    fn notify_created_source(&mut self, changes: Changes) {
        if let Some(signal) = &self.signal {
            signal.queue(changes);
        } else if let Err(error) = self.refresh() {
            self.watch_warning = Some(format!("Source created. Refresh assets: {error:#}"));
        }
    }

    pub(in crate::editor) fn open_script(&self, id: &AssetId) -> Result<()> {
        crate::platform::open_document(&self.script_path(id)?)
    }

    pub(in crate::editor) fn read_script(&self, id: &AssetId) -> Result<(PathBuf, String)> {
        if id.as_str().starts_with("shader/") {
            let directory = RuntimeAssetDir::open(&project_root(&self.root)?.join("assets"))?;
            return Ok((directory.require(id)?, directory.load_project_shader(id)?));
        }
        #[cfg(feature = "wasm")]
        if id.as_str().starts_with("plugin/") {
            return read_rust_source(self.script_path(id)?);
        }
        let directory = script_directory(&self.root, id)?;
        Ok((directory.require(id)?, directory.load_script(id)?))
    }

    #[cfg(feature = "wasm")]
    pub(in crate::editor) fn read_rust_module(
        &self,
        id: &AssetId,
        module: &Path,
    ) -> Result<(PathBuf, String)> {
        read_rust_source(self.rust_module_path(id, module)?)
    }

    #[cfg(feature = "wasm")]
    pub(in crate::editor) fn create_rust_module(
        &mut self,
        id: &AssetId,
        name: &str,
        entry: Option<(&Path, &str, &str)>,
        source: &str,
    ) -> Result<(PathBuf, String)> {
        let root = project_root(&self.root)?;
        crate::editor::project_rust::sources::create_module_with_source(
            &root,
            id,
            name,
            entry,
            source,
            |path, saved, updated| {
                self.save_source(
                    path,
                    saved,
                    updated,
                    self.rust_module_path(id, Path::new("lib.rs"))?,
                    |assets| assets.read_rust_module(id, Path::new("lib.rs")),
                )
            },
        )
    }

    #[cfg(feature = "wasm")]
    fn rust_module_path(&self, id: &AssetId, module: &Path) -> Result<PathBuf> {
        crate::editor::project_rust::sources::path(&project_root(&self.root)?, id, module)
    }

    fn script_path(&self, id: &AssetId) -> Result<PathBuf> {
        #[cfg(feature = "wasm")]
        if id.as_str().starts_with("plugin/") {
            return crate::editor::project_rust::source_path(&project_root(&self.root)?, id);
        }
        resolve_script(&self.root, id)
    }

    pub(in crate::editor) fn save_script(
        &mut self,
        id: &AssetId,
        path: &Path,
        saved: &str,
        text: &str,
    ) -> Result<()> {
        let _lock = if id.as_str().starts_with("script/") {
            Some(lock_asset_updates(
                &project_root(&self.root)?.join("assets"),
            )?)
        } else {
            None
        };
        let resolved = self.script_path(id)?;
        #[cfg(feature = "wasm")]
        let _entry_lock = if id.as_str().starts_with("plugin/") {
            Some(crate::editor::project_rust::sources::lock_entry(&resolved)?)
        } else {
            None
        };
        self.save_source(path, saved, text, resolved, |assets| assets.read_script(id))
    }

    #[cfg(feature = "wasm")]
    pub(in crate::editor) fn save_rust_module(
        &mut self,
        id: &AssetId,
        module: &Path,
        path: &Path,
        saved: &str,
        text: &str,
    ) -> Result<()> {
        if module == Path::new("lib.rs") {
            return self.save_script(id, path, saved, text);
        }
        self.save_source(
            path,
            saved,
            text,
            self.rust_module_path(id, module)?,
            |assets| assets.read_rust_module(id, module),
        )
    }

    fn save_source(
        &mut self,
        path: &Path,
        saved: &str,
        text: &str,
        resolved: PathBuf,
        read_latest: impl FnOnce(&Self) -> Result<(PathBuf, String)>,
    ) -> Result<()> {
        ensure!(
            text.len() <= MAX_SCRIPT_SOURCE_BYTES,
            "Script exceeds the 64 KiB source limit"
        );
        ensure!(!text.contains('\0'), "Script contains a NUL byte");
        ensure!(
            resolved == path,
            "Script moved on disk from {}. Reload its current location before saving.",
            path.display()
        );
        let stage = stage_source(path, text)?;
        let (latest_path, latest_source) = read_latest(self)
            .with_context(|| format!("Could not check {} before saving", path.display()))?;
        ensure!(
            latest_path == path && latest_source == saved,
            "Script changed on disk. Copy your edits before reloading {}.",
            path.display()
        );
        stage
            .persist(path)
            .map_err(|error| error.error)
            .with_context(|| {
                format!(
                    "Could not replace {}. Check write permissions and file locks, then save again",
                    path.display()
                )
            })?;
        self.script_save_generation = self.script_save_generation.saturating_add(1);
        Ok(())
    }
}

fn stage_source(path: &Path, text: &str) -> Result<tempfile::NamedTempFile> {
    let permissions = std::fs::metadata(path)
        .with_context(|| format!("Could not check permissions for {}", path.display()))?
        .permissions();
    ensure!(
        !permissions.readonly(),
        "Script is read-only. Check write permissions for {} before saving again.",
        path.display()
    );
    let parent = path.parent().context("Script has no parent")?;
    let mut stage = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("Could not create a temporary file for {}", path.display()))?;
    stage
        .write_all(text.as_bytes())
        .and_then(|()| stage.as_file().set_permissions(permissions))
        .and_then(|()| stage.as_file().sync_all())
        .with_context(|| format!("Could not prepare {} for saving", path.display()))?;
    Ok(stage)
}

#[cfg(feature = "wasm")]
fn read_rust_source(path: PathBuf) -> Result<(PathBuf, String)> {
    let text = crate::editor::project_rust::sources::read_source(&path)?;
    Ok((path, text))
}

fn resolve_script(root: &Path, id: &AssetId) -> Result<PathBuf> {
    script_directory(root, id)?.require(id)
}

fn script_directory(root: &Path, id: &AssetId) -> Result<RuntimeAssetDir> {
    id.script_relative_path()?;
    RuntimeAssetDir::open(&project_root(root)?.join("assets"))
}

fn write_starter(root: &Path, name: &str) -> Result<(AssetId, PathBuf)> {
    let root = project_root(root)?;
    let name = name.trim();
    ensure!(
        !name.is_empty() && !name.contains('/'),
        "Enter a script name using lowercase letters, digits, hyphens or underscores"
    );
    let id = AssetId::parse(format!("script/{name}"))?;
    let relative = runtime_relative_path(&id)?;
    let destination = Path::new("assets").join(&relative);
    let relative = relative.to_str().context("Invalid script asset path")?;
    let assets = root.join("assets");
    let output = root.join(&destination);

    prepare_parent(&root, &destination, true)?;
    let _lock = lock_asset_updates(&assets)?;
    let directory = RuntimeAssetDir::open(&assets)?;
    ensure!(
        directory.relative_path(&id)? == relative,
        "Script asset {id} already has a registered location"
    );
    directory.validate_destination(&id, relative)?;
    require_absent(&output)?;
    let mut file = tempfile::NamedTempFile::new_in(output.parent().expect("script parent"))?;
    file.write_all(STARTER.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(&output)
        .with_context(|| format!("Create {}", destination.display()))?;
    Ok((id, destination))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[cfg(feature = "luau")]
    #[test]
    fn created_luau_starter_moves_its_entity() -> Result<()> {
        let root = tempfile::tempdir()?;
        write_starter(root.path(), "starter")?;
        fs::write(root.path().join("project.json"), br#"{
            "version":1,"title":"Starter","default_scene":"lab",
            "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
                "type":"entities","entities":[{"id":"test","name":"Test","visual":{"type":"cube"},
                    "components":[{"type":"zeph/luau-script","version":1,"fields":{"source":"script/starter"}}]}]
            }}]}"#)?;
        let project = zeph_render::Project::load(root.path())?;
        let mut scene = zeph_render::SceneRenderer::new(&project, 0)?;
        scene.advance_simulation(std::time::Duration::from_millis(17))?;
        let (_, translation) = scene.authored_translations().next().unwrap();
        assert!(translation[0] > 0.016 && translation[0] < 0.017);
        assert!(scene.entity_script_fault("test").is_none());
        Ok(())
    }

    #[test]
    fn create_script_rejects_existing_file_and_registered_id() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert!(write_starter(root.path(), "../outside").is_err());
        assert!(!root.path().join("assets").exists());
        let (id, path) = write_starter(root.path(), "entity-motion")?;
        assert_eq!(id.as_str(), "script/entity-motion");
        assert_eq!(path, Path::new("assets/script/entity-motion.luau"));
        assert_eq!(zeph_asset::load_script(root.path(), &id)?, STARTER);

        let output = root.path().join(&path);
        fs::write(&output, "return 42")?;
        assert!(write_starter(root.path(), "entity-motion").is_err());
        assert_eq!(fs::read_to_string(&output)?, "return 42");

        let assets = root.path().join("assets");
        let mut directory = RuntimeAssetDir::open(&assets)?;
        directory.set_path(&id, "moved script.luau")?;
        fs::write(
            assets.join(zeph_asset::RUNTIME_LOCATIONS_FILE),
            directory.encode()?,
        )?;
        let moved = assets.join("moved script.luau");
        fs::rename(&output, &moved)?;
        assert!(write_starter(root.path(), "entity-motion").is_err());
        assert!(!output.exists());
        assert_eq!(zeph_asset::load_script(root.path(), &id)?, "return 42");
        assert_eq!(resolve_script(root.path(), &id)?, moved.canonicalize()?);
        assert!(resolve_script(root.path(), &AssetId::parse("audio/other")?).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn create_script_rejects_a_linked_destination_directory() -> Result<()> {
        let root = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let assets = root.path().join("assets");
        fs::create_dir(&assets)?;
        std::os::unix::fs::symlink(outside.path(), assets.join("script"))?;
        assert!(write_starter(root.path(), "entity-motion").is_err());
        assert!(fs::read_dir(outside.path())?.next().is_none());
        Ok(())
    }
}
