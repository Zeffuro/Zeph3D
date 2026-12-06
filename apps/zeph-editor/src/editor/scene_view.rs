use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::Editor;

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u32,
    hidden_ui: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct SceneView {
    path: Option<PathBuf>,
    hidden_ui: BTreeSet<String>,
}

impl SceneView {
    fn load(path: PathBuf) -> Result<Self> {
        let hidden_ui = Self::decode(Self::read(&path)?.as_deref())?;
        Ok(Self {
            path: Some(path),
            hidden_ui,
        })
    }

    fn read(path: &Path) -> Result<Option<Vec<u8>>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            "Scene view settings exceed 64 KiB"
        );
        Ok(Some(bytes))
    }

    fn decode(source: Option<&[u8]>) -> Result<BTreeSet<String>> {
        let Some(source) = source else {
            return Ok(BTreeSet::new());
        };
        let settings: Settings = serde_json::from_slice(source)?;
        ensure!(
            settings.version == VERSION,
            "Unsupported scene view settings version"
        );
        Ok(settings.hidden_ui)
    }

    fn set_ui_hidden(&mut self, scene: &str, hidden: bool) -> Result<()> {
        let update = |scenes: &mut BTreeSet<String>| {
            if hidden {
                scenes.insert(scene.to_owned())
            } else {
                scenes.remove(scene)
            }
        };
        let Some(path) = self.path.as_deref() else {
            update(&mut self.hidden_ui);
            return Ok(());
        };
        let original = Self::read(path)?;
        let mut hidden_ui = Self::decode(original.as_deref())?;
        if update(&mut hidden_ui) {
            let settings = Settings {
                version: VERSION,
                hidden_ui,
            };
            let bytes = serde_json::to_vec(&settings)?;
            ensure!(
                bytes.len() as u64 <= MAX_BYTES,
                "Scene view settings exceed 64 KiB"
            );
            let directory = path
                .parent()
                .context("Scene view settings have no directory")?;
            fs::create_dir_all(directory)?;
            let mut stage = tempfile::NamedTempFile::new_in(directory)?;
            stage.write_all(&bytes)?;
            stage.as_file().sync_all()?;
            ensure!(
                Self::read(path)? == original,
                "Scene view settings changed on disk"
            );
            if original.is_some() {
                stage.persist(path)?;
            } else {
                stage.persist_noclobber(path)?;
            }
            hidden_ui = settings.hidden_ui;
        }
        self.hidden_ui = hidden_ui;
        Ok(())
    }
}

impl Editor {
    pub(super) fn load_scene_view(&mut self, state_directory: Option<&Path>) {
        let Some((directory, document)) = state_directory.zip(self.document.as_ref()) else {
            return;
        };
        let path = state_path(directory, document.project_root_identity());
        match SceneView::load(path.clone()) {
            Ok(view) => self.scene_view = view,
            Err(error) => {
                self.error = Some(format!(
                    "Load scene view settings {}: {error:#}",
                    path.display()
                ));
                self.scene_view = SceneView {
                    path: Some(path),
                    ..Default::default()
                };
            }
        }
    }

    pub(super) fn scene_ui_hidden(&self) -> bool {
        self.scene_view.hidden_ui.contains(&self.selected)
    }

    pub(super) fn can_hide_scene_ui(&self) -> bool {
        !self.play.active()
            && self.runtime_ui_preview().is_none()
            && self
                .session
                .project()
                .scene_index(Some(&self.selected))
                .is_ok_and(|index| self.session.project().scenes[index].has_runtime_ui())
    }

    pub(super) fn set_scene_ui_hidden(&mut self, hidden: bool) -> Result<()> {
        ensure!(
            self.can_hide_scene_ui(),
            "Open a Scene view with runtime UI attached"
        );
        self.scene_view
            .set_ui_hidden(&self.selected, hidden)
            .context("Save scene view settings")?;
        self.preview_pending = true;
        Ok(())
    }
}

fn state_path(directory: &Path, project_root: &Path) -> PathBuf {
    let key = blake3::hash(project_root.as_os_str().as_encoded_bytes());
    directory.join("scene-views").join(format!("{key}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Document;

    #[test]
    fn scene_view_visibility_reopens_from_local_state_without_touching_project() -> Result<()> {
        let project = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let path = project.path().join("project.json");
        let manifest = br#"{
            "version":1,"title":"Project","default_scene":"room",
            "scenes":[
                {"id":"room","title":"Room","background":[0,0,0],"geometry":{"type":"triangle"}},
                {"id":"garden","title":"Garden","background":[0,0,0],"geometry":{"type":"triangle"}}
            ]
        }"#;
        fs::write(&path, manifest)?;
        let (document, session) = Document::load(&path)?;
        let view_path = state_path(state.path(), document.project_root_identity());
        let mut view = SceneView::load(view_path.clone())?;
        assert!(view.hidden_ui.is_empty());
        view.set_ui_hidden("room", true)?;
        assert!(view.hidden_ui.contains("room"));
        assert!(!session.is_dirty());
        assert!(!session.can_undo());
        assert_eq!(fs::read(&path)?, manifest);
        assert_eq!(fs::read_dir(project.path())?.count(), 1);
        let mut reopened = SceneView::load(view_path.clone())?;
        assert!(reopened.hidden_ui.contains("room"));
        assert!(!reopened.hidden_ui.contains("garden"));
        reopened.set_ui_hidden("room", false)?;
        assert!(SceneView::load(view_path)?.hidden_ui.is_empty());
        Ok(())
    }
}
