use std::{collections::HashSet, io::ErrorKind, mem};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, CookedAssetDir, RuntimeAssetDir};
use zeph_ui::{Document, Intent, Layer, LayerConfig, SCHEMA_VERSION, Widget};

use super::Change;
use crate::{
    Project, RuntimeUiMode,
    runtime_ui::{self, PlayerControls, UiRoot},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuntimeUiStarter {
    Blank { page: Layer },
    Hud,
    Controls,
    Title { start_scene: Option<String> },
}

#[derive(Debug)]
pub(in crate::editing) struct AttachmentChange {
    pub(in crate::editing) scene: usize,
    root: Option<UiRoot>,
    mode: Option<RuntimeUiMode>,
    document: Option<(AssetId, Option<Document>)>,
}

impl AttachmentChange {
    pub(in crate::editing) fn differs(&self, project: &Project) -> bool {
        let current = &project.scenes[self.scene];
        let mode = self
            .mode
            .unwrap_or_else(|| RuntimeUiMode::for_local_root(self.root.is_some()));
        self.document.is_some()
            || self.root != current.runtime_ui
            || mode != current.runtime_ui_mode()
    }

    pub(in crate::editing) fn swap(&mut self, project: &mut Project) {
        std::mem::swap(&mut self.root, &mut project.scenes[self.scene].runtime_ui);
        mem::swap(
            &mut self.mode,
            &mut project.scenes[self.scene].runtime_ui_mode,
        );
        if let Some((id, document)) = &mut self.document {
            *document = match document.take() {
                Some(document) => project.runtime_ui_overrides.insert(id.clone(), document),
                None => project.runtime_ui_overrides.remove(id),
            };
        }
    }
}

impl Project {
    pub fn next_finish_document(&self, scene: &str) -> Result<AssetId> {
        unattached_scene(self, scene)?;
        let assets = self.ui_asset_directory()?;
        let used: HashSet<_> = self.runtime_ui_asset_ids().collect();
        for number in 1..=usize::MAX {
            let suffix = if number == 1 {
                String::new()
            } else {
                format!("-{number}")
            };
            let stem = scene.get(..237 - suffix.len()).unwrap_or(scene);
            let id = AssetId::parse(format!("ui/{stem}-finish-ui{suffix}"))?;
            if !used.contains(&id)
                && self.runtime_ui(&id).is_none()
                && source_conflict(&assets, &id)?.is_none()
            {
                return Ok(id);
            }
        }
        anyhow::bail!("No available finish UI document name for {scene}")
    }

    pub fn validate_runtime_ui_creation(&self, scene: &str, document: &AssetId) -> Result<()> {
        self.runtime_ui_creation_target(scene, document).map(drop)
    }

    pub(super) fn runtime_ui_creation_target(
        &self,
        scene: &str,
        document: &AssetId,
    ) -> Result<usize> {
        let index = unattached_scene(self, scene)?;
        ensure!(
            !self.runtime_ui_asset_ids().any(|id| id == document)
                && self.runtime_ui(document).is_none(),
            "Runtime UI document {document} is already in use"
        );
        if let Some(reason) = source_conflict(&self.ui_asset_directory()?, document)? {
            anyhow::bail!("{reason}");
        }
        Ok(index)
    }

    fn ui_asset_directory(&self) -> Result<RuntimeAssetDir> {
        RuntimeAssetDir::open(
            self.cooked_asset_root
                .as_deref()
                .context("Open a project directory first")?,
        )
    }
}

fn source_conflict(assets: &RuntimeAssetDir, document: &AssetId) -> Result<Option<String>> {
    let relative = runtime_ui::runtime_ui_relative_path(document)?;
    let path = relative.to_str().context("invalid UI asset path")?;
    if let Some(owner) = assets.registered_id(path)
        && owner != document
    {
        return Ok(Some(format!(
            "Runtime UI path {path} is registered to {owner}"
        )));
    }
    if assets.relative_path(document)? != path {
        return Ok(Some(format!(
            "Runtime UI document {document} has a registered source path"
        )));
    }
    match assets.require(document) {
        Ok(_) => Ok(Some(format!(
            "Runtime UI document {document} already exists on disk"
        ))),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn unattached_scene(project: &Project, scene: &str) -> Result<usize> {
    let index = project.scene_index(Some(scene))?;
    let target = &project.scenes[index];
    ensure!(
        target.entities().is_some(),
        "Choose an authored entity scene"
    );
    ensure!(
        !target.has_runtime_ui_override(),
        "This scene already has a local runtime UI document"
    );
    Ok(index)
}

pub(in crate::editing) fn link(project: &mut Project, scene: &str, source: &str) -> Result<Change> {
    let scene = unattached_scene(project, scene)?;
    let source = &project.scenes[project.scene_index(Some(source))?];
    let mut root = source
        .effective_runtime_ui()
        .cloned()
        .context("The source scene has no runtime UI")?;
    root.startup_page = None;
    root.gameplay_visibility.clear();
    change_binding(project, scene, root)
}

pub(in crate::editing) fn set_startup_page(
    project: &mut Project,
    scene: &str,
    page: Option<Layer>,
) -> Result<Change> {
    let scene = project.scene_index(Some(scene))?;
    let mut root = project.scenes[scene].require_local_runtime_ui()?.clone();
    root.startup_page = page;
    change_binding(project, scene, root)
}

fn change_binding(project: &mut Project, scene: usize, root: UiRoot) -> Result<Change> {
    validate_binding(project, scene, &root)?;
    let mut attachment = AttachmentChange {
        scene,
        root: Some(root),
        mode: None,
        document: None,
    };
    attachment.swap(project);
    Ok(Change::RuntimeUiAttachment(Box::new(attachment)))
}

pub(in crate::editing) fn set_script_widget(
    project: &mut Project,
    scene: &str,
    widget: zeph_ui::WidgetId,
    name: Option<String>,
) -> Result<Change> {
    let scene = project.scene_index(Some(scene))?;
    let definition = &project.scenes[scene];
    ensure!(
        definition.entities().is_some(),
        "Script widgets require an authored entity scene"
    );
    let mut root = definition.require_local_runtime_ui()?.clone();
    let document = project
        .runtime_ui(root.document())
        .context("Runtime UI document is missing")?;
    ensure!(
        document.nodes.iter().any(|node| node.id == widget),
        "Widget {widget} is missing from this scene's UI"
    );
    root.script_widgets.retain(|_, id| *id != widget);
    if let Some(name) = name {
        ensure!(
            !root.script_widgets.contains_key(&name),
            "Script widget name {name:?} is already in use"
        );
        root.script_widgets.insert(name, widget);
    }
    change_binding(project, scene, root)
}

fn validate_binding(project: &Project, scene: usize, root: &UiRoot) -> Result<()> {
    let id = root.document();
    let document = project
        .runtime_ui(id)
        .with_context(|| format!("Runtime UI document {id} is not loaded"))?;
    root.validate_gameplay_bindings(
        &project.gameplay_variables_for(project.scenes[scene].entities()),
    )?;
    project.validate_scene_ui_binding(&project.scenes[scene], root, document)
}

pub(in crate::editing) fn set_mode(
    project: &mut Project,
    scene: &str,
    mode: RuntimeUiMode,
) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let scene = &project.scenes[index];
    ensure!(
        scene.entities().is_some(),
        "Choose an authored entity scene"
    );
    let mut root = scene.runtime_ui.clone();
    match mode {
        RuntimeUiMode::Override => {
            if root.is_none() {
                root = project.default_runtime_ui.clone();
            }
            validate_binding(
                project,
                index,
                root.as_ref().context("Create or link a scene UI first")?,
            )?;
        }
        RuntimeUiMode::Inherit => {
            if let Some(default) = &project.default_runtime_ui {
                validate_binding(project, index, default)?;
            }
        }
        RuntimeUiMode::Disabled => {}
    }
    let mut change = AttachmentChange {
        scene: index,
        mode: (mode != RuntimeUiMode::for_local_root(root.is_some())).then_some(mode),
        root,
        document: None,
    };
    change.swap(project);
    Ok(Change::RuntimeUiAttachment(Box::new(change)))
}

pub(in crate::editing) fn set_default(
    project: &mut Project,
    source_scene: Option<&str>,
) -> Result<Change> {
    let root = source_scene
        .map(|id| {
            let scene = &project.scenes[project.scene_index(Some(id))?];
            Ok::<_, anyhow::Error>(scene.require_local_runtime_ui()?.clone())
        })
        .transpose()?;
    if let Some(root) = &root {
        Project::validate_default_root(root, project.game_variables())?;
        let document = project
            .runtime_ui(root.document())
            .context("Default UI document is missing")?;
        project.validate_default_runtime_ui_document(root, document)?;
        for scene in project.scenes.iter().filter(|scene| {
            scene.entities().is_some() && scene.runtime_ui_mode() == RuntimeUiMode::Inherit
        }) {
            project.validate_scene_ui_binding(scene, root, document)?;
        }
    }
    let before = mem::replace(&mut project.default_runtime_ui, root);
    if before != project.default_runtime_ui {
        project.refresh_inherited_runtime_ui();
    }
    Ok(Change::DefaultRuntimeUi(Box::new(before)))
}

pub(in crate::editing) fn create(
    project: &mut Project,
    scene: &str,
    id: AssetId,
    font: AssetId,
    starter: RuntimeUiStarter,
) -> Result<Change> {
    let index = project.runtime_ui_creation_target(scene, &id)?;
    let target = &project.scenes[index];
    let mut root = UiRoot::authored(id.clone(), font.clone());
    if matches!(starter, RuntimeUiStarter::Controls) {
        root.player_controls = Some(PlayerControls {
            page: Layer::named("controls")?,
            bindings: 12,
            status: 13,
        });
    }
    let document = starter.build(&target.title, scene)?;
    attach_created_ui(project, index, root, document, font)
}

pub(super) fn attach_created_ui(
    project: &mut Project,
    scene: usize,
    root: UiRoot,
    document: Document,
    font: AssetId,
) -> Result<Change> {
    let id = root.document().clone();
    root.validate()?;
    runtime_ui::validate_document(&id, &document)?;
    project.validate_scene_ui_binding(&project.scenes[scene], &root, &document)?;
    let texture = CookedAssetDir::open(
        project
            .cooked_asset_root
            .as_deref()
            .expect("checked asset root"),
    )?
    .load_texture(&font)
    .with_context(|| format!("Load runtime UI font {font}"))?;
    runtime_ui::validate_font(&font, texture.dimensions(), true)?;
    project.textures.insert(font, texture);
    let mut attachment = AttachmentChange {
        scene,
        root: Some(root),
        mode: None,
        document: Some((id, Some(document))),
    };
    attachment.swap(project);
    Ok(Change::RuntimeUiAttachment(Box::new(attachment)))
}

impl RuntimeUiStarter {
    fn build(self, title: &str, scene: &str) -> Result<Document> {
        let mut document = Document::from_json(match &self {
            Self::Blank { page } => {
                ensure!(
                    matches!(page, Layer::Named(_)),
                    "Choose a named startup page"
                );
                return Ok(Document {
                    schema_version: SCHEMA_VERSION,
                    reference_resolution: None,
                    startup_layer: *page,
                    nodes: Vec::new(),
                    text_styles: Default::default(),
                    button_appearances: Default::default(),
                    layers: vec![LayerConfig {
                        layer: *page,
                        focus: None,
                        policy: None,
                    }],
                });
            }
            Self::Hud => HUD.as_bytes(),
            Self::Controls => include_bytes!("starter/controls.json"),
            Self::Title { .. } => include_bytes!("starter/title.json"),
        })?;
        let title: String = title.chars().filter(|ch| !ch.is_control()).collect();
        let title = title.trim();
        let label = if title.is_empty() {
            "Game"
        } else {
            &title[..title.floor_char_boundary(144)]
        };
        let heading = match self {
            Self::Hud | Self::Controls => 2,
            Self::Title { .. } => 3,
            Self::Blank { .. } => unreachable!("blank starter has no heading"),
        };
        document
            .nodes
            .iter_mut()
            .find(|node| node.id == heading)
            .unwrap()
            .text = label.into();
        if let Self::Title { start_scene } = self {
            match start_scene {
                Some(target) => {
                    ensure!(target != scene, "Choose another scene for Start");
                    let id = AssetId::parse(format!("scene/start/{target}"))?;
                    document
                        .nodes
                        .iter_mut()
                        .find(|node| node.id == 4)
                        .unwrap()
                        .kind = Widget::Button {
                        intent: Intent::HostAction { id },
                    };
                }
                None => {
                    document.nodes.retain(|node| node.id != 4);
                    document
                        .layers
                        .iter_mut()
                        .find(|page| page.layer == document.startup_layer)
                        .expect("title starter has a startup page")
                        .focus = Some(5);
                }
            }
        }
        Ok(document)
    }
}

const HUD: &str = r#"{
  "schema_version":2,
  "nodes":[
    {"id":1,"layer":"hud","kind":{"type":"panel"},"layout":{"size":[260,56],"padding":[16,10,16,10],"clip":true}},
    {"id":2,"parent":1,"kind":{"type":"shaped_label","wrap":true},"style":"title","text":"Game","layout":{"anchor":["stretch","stretch"]}}
  ]
}"#;

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use zeph_ui::menu::Menu;

    use super::*;
    use crate::editing::{EditCommand, EditSession};

    #[test]
    fn controls_starter_attaches_and_reopens_with_visible_focusable_controls() -> Result<()> {
        let project = tempfile::tempdir()?;
        let manifest = project.path().join("project.json");
        fs::write(
            &manifest,
            br#"{"version":1,"title":"Studio","default_scene":"main",
                "scenes":[{"id":"main","title":"Flight Deck","background":[0,0,0],
                           "geometry":{"type":"entities","entities":[]}}]}"#,
        )?;
        let font = AssetId::parse("texture/shaped-ui-font")?;
        let asset_root = project.path().join("assets");
        fs::create_dir_all(asset_root.join("texture"))?;
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../projects/showcase/assets/texture/shaped-ui-font.zasset"),
            asset_root.join(font.relative_path()),
        )?;
        let mut session = EditSession::load_manifest(&manifest)?;
        let initial = session.manifest_json()?;
        let id = AssetId::parse("ui/flight-deck")?;
        session.execute(EditCommand::CreateRuntimeUi {
            scene: "main".into(),
            document: id.clone(),
            font,
            starter: RuntimeUiStarter::Controls,
        })?;
        let saved = session.manifest_json()?;
        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.manifest_json()?, initial);
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.manifest_json()?, saved);
        fs::write(&manifest, saved)?;

        let reopened = Project::load_manifest(&manifest)?;
        let controls = reopened.scenes[0].player_controls().unwrap();
        let document = reopened.runtime_ui(&id).unwrap();
        assert_eq!(document.startup_layer, Layer::Hud);
        assert_eq!(
            document.layer_config(controls.page).unwrap().focus,
            Some(controls.bindings)
        );
        assert!(document.nodes.iter().any(|node| node.text == "Flight Deck"));
        let mut menu = Menu::new(document.clone())?;
        for viewport in [[960.0, 540.0], [540.0, 960.0], [3440.0, 1440.0]] {
            for (page, required) in [
                (Layer::Hud, &[3][..]),
                (Layer::Pause, &[6, 7]),
                (
                    controls.page,
                    &[controls.bindings, controls.status, 15, 16, 17],
                ),
            ] {
                menu.set_preview(Some((page, [12.0; 4])));
                menu.layout(viewport, [0.0; 4])?;
                for id in required {
                    let item = menu
                        .ui()
                        .items()
                        .iter()
                        .find(|item| item.id == *id)
                        .unwrap();
                    assert!(!item.rect.is_empty(), "{page:?}: {id} at {viewport:?}");
                    assert_eq!(
                        item.rect.intersect(item.clip),
                        item.rect,
                        "{page:?}: {id} at {viewport:?}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn title_starter_keeps_controls_visible_at_landscape_and_portrait_sizes() -> Result<()> {
        let title = Layer::named("title")?;
        let credits = Layer::named("credits")?;
        for target in [Some("world".to_owned()), None] {
            let has_start = target.is_some();
            let document = RuntimeUiStarter::Title {
                start_scene: target,
            }
            .build("Flight Deck", "menu")?;
            assert_eq!(document.startup_layer, title);
            assert_eq!(document.reference_resolution, Some([960, 600]));
            assert_eq!(
                document.layer_config(title).unwrap().focus,
                Some(if has_start { 4 } else { 5 })
            );
            assert_eq!(document.layer_config(credits).unwrap().focus, Some(17));
            let mut menu = Menu::new(document)?;
            for viewport in [[960.0, 600.0], [640.0, 960.0], [3440.0, 1440.0]] {
                for (page, required) in [
                    (title, &[5, 7, 6][..]),
                    (credits, &[17]),
                    (Layer::Settings, &[11, 12, 13]),
                ] {
                    menu.set_preview(Some((page, [12.0; 4])));
                    menu.layout(viewport, [0.0; 4])?;
                    for id in required {
                        let item = menu
                            .ui()
                            .items()
                            .iter()
                            .find(|item| item.id == *id)
                            .unwrap();
                        assert!(!item.rect.is_empty(), "{page:?}: {id} at {viewport:?}");
                        assert_eq!(
                            item.rect.intersect(item.clip),
                            item.rect,
                            "{page:?}: {id} at {viewport:?}"
                        );
                    }
                    if page == title {
                        assert_eq!(menu.ui().items().iter().any(|item| item.id == 4), has_start);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn create_runtime_ui_rejects_conflicting_sources_and_invalid_start_targets() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let manifest = root.join("project.json");
        fs::write(
            &manifest,
            br#"{
          "version":1,"title":"Studio","default_scene":"main",
          "scenes":[{"id":"main","title":"Main","background":[0,0,0],
                     "geometry":{"type":"entities","entities":[]}},
                    {"id":"world","title":"World","background":[0,0,0],
                     "geometry":{"type":"entities","entities":[]}}]
        }"#,
        )?;
        let assets = root.join("assets");
        fs::create_dir_all(assets.join("ui"))?;
        let mut session = EditSession::load_manifest(&manifest)?;
        let initial = session.manifest_json()?;
        let id = AssetId::parse("ui/new-title")?;
        let font = AssetId::parse("texture/shaped-ui-font")?;
        let create = |target: &str| EditCommand::CreateRuntimeUi {
            scene: "main".into(),
            document: id.clone(),
            font: font.clone(),
            starter: RuntimeUiStarter::Title {
                start_scene: Some(target.into()),
            },
        };
        let source = assets.join("ui/new-title.json");
        fs::write(&source, b"existing source")?;
        let error = session.execute(create("world")).unwrap_err();
        assert!(format!("{error:#}").contains("already exists on disk"));
        assert_eq!(fs::read(&source)?, b"existing source");
        fs::remove_file(&source)?;
        assert!(session.execute(create("main")).is_err());
        assert!(session.execute(create("missing")).is_err());
        assert_eq!(session.manifest_json()?, initial);
        assert!(!session.is_dirty());
        assert!(
            session.execute(create("world")).is_err(),
            "font must be present"
        );

        fs::create_dir(assets.join("texture"))?;
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../projects/showcase/assets/texture/shaped-ui-font.zasset"),
            assets.join(font.relative_path()),
        )?;
        session.execute(create("world"))?;
        let saved = session.manifest_json()?;
        assert!(session.execute(create("world")).is_err());
        fs::write(&manifest, &saved)?;
        let loaded = Project::load_manifest(&manifest)?;
        let document = loaded.runtime_ui(&id).unwrap();
        assert_eq!(document.startup_layer, Layer::named("title")?);
        assert!(loaded.runtime_ui_source_ids().next().is_none());
        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.manifest_json()?, initial);
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.manifest_json()?, saved);
        Ok(())
    }
}
