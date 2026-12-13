use super::{EditCommand, EditSession, Layer, Result, RuntimeUiEdit, WidgetPanel, egui};
use serde_json::json;
use zeph_asset::AssetId;

const SCENE_NOTICE: &str = "Component overrides apply in 2 scenes.";
const SCRIPT_NOTICE: &str = "Script names apply only to this scene.";
const INHERITED_SCRIPT_NOTICE: &str = "Script names come from Project Default UI.";

fn linked_project() -> Result<Vec<u8>> {
    linked_project_on(Layer::Pause)
}

fn linked_project_on(page: Layer) -> Result<Vec<u8>> {
    let scene = |id: &str, title: &str, document: &str| {
        json!({
            "id": id, "title": title, "background": [0, 0, 0],
            "geometry": {"type":"entities", "entities":[]},
            "runtime_ui": {"document": document, "font":"texture/canvas-font"}
        })
    };
    let manifest = json!({
        "version":1, "title":"Linked widget scope", "default_scene":"courtyard",
        "scenes": [
            scene("source", "Component Workshop", "ui/source"),
            scene("courtyard", "Lantern Courtyard", "ui/trail-hud"),
            scene("garden", "Signal Garden", "ui/trail-hud")
        ],
        "runtime_ui_overrides": {
            "ui/source": {"schema_version":3, "nodes":[
                {"id":50, "kind":{"type":"label"}, "text":"Keep going"}
            ]},
            "ui/trail-hud": {"schema_version":3, "nodes":[]}
        }
    });
    let source = AssetId::parse("ui/source")?;
    let document = AssetId::parse("ui/trail-hud")?;
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    session.execute(EditCommand::EditRuntimeUi {
        document: source.clone(),
        operation: RuntimeUiEdit::DefineComponent {
            name: "trail-label".into(),
            widget: 50,
        },
    })?;
    session.execute(EditCommand::EditRuntimeUi {
        document: document.clone(),
        operation: RuntimeUiEdit::InsertComponent {
            name: "trail-label".into(),
            page,
            parent: None,
        },
    })?;
    session.manifest_json()
}

#[test]
fn linked_hud_label_edits_goal_binding_only_on_the_selected_scene() -> Result<()> {
    let mut session = EditSession::read_manifest(linked_project_on(Layer::Hud)?.as_slice())?;
    session.execute(EditCommand::SetGameplayValue {
        scene: "courtyard".into(),
        name: "finish_status".into(),
        value: Some(zeph_render::GameplayValue::Text("Start".into())),
    })?;
    session.execute(EditCommand::SetHudGameplayLabel {
        scene: "courtyard".into(),
        widget: 1,
        binding: Some(zeph_render::HudGameplayLabelBinding {
            variable: "finish_status".into(),
            prefix: String::new(),
        }),
    })?;
    let original = session.manifest_json()?;
    let mut panel = WidgetPanel::with_session(session, tempfile::tempdir()?, "courtyard", 1)?;
    panel.inspector = true;
    panel
        .context
        .global_style_mut(|style| style.animation_time = 0.0);
    panel.click("Search properties");
    panel.replace_text("gameplay text");
    let scope = "Gameplay text applies only to this scene.";
    assert!(panel.position(scope).y < panel.position("Gameplay variable").y);
    assert_eq!(panel.editor.workflow_gameplay_labels().unwrap().1[0].0, 1);
    panel.click("finish_status");
    panel.click("Static text");
    panel.click("Apply binding");
    let edited = panel.editor.session.manifest_json()?;
    assert_ne!(original, edited);
    let restored = EditSession::read_manifest(edited.as_slice())?;
    for id in ["courtyard", "garden"] {
        let scene = restored.inspect_scene(id)?.scene;
        assert!(scene.hud_gameplay_label(1).is_none());
        let document = scene.runtime_ui_id().unwrap();
        let link = restored.project().linked_ui_widget(document, 1).unwrap();
        assert!(!link.overridden);
        assert_eq!(
            restored.project().runtime_ui(document).unwrap().nodes[0].text,
            "Keep going"
        );
    }
    panel.undo()?;
    assert_eq!(panel.editor.session.manifest_json()?, original);

    let mut defaults = restored;
    defaults.execute(EditCommand::SetGameVariable {
        name: "banner".into(),
        value: Some(zeph_render::GameplayValue::Text("Start".into())),
    })?;
    defaults.execute(EditCommand::SetHudGameplayLabel {
        scene: "courtyard".into(),
        widget: 1,
        binding: Some(zeph_render::HudGameplayLabelBinding {
            variable: "game/banner".into(),
            prefix: String::new(),
        }),
    })?;
    defaults.execute(EditCommand::SetDefaultRuntimeUi {
        source_scene: Some("courtyard".into()),
    })?;
    defaults.execute(EditCommand::SetSceneRuntimeUiMode {
        scene: "garden".into(),
        mode: zeph_render::RuntimeUiMode::Inherit,
    })?;
    let before = defaults.manifest_json()?;
    let mut inherited = WidgetPanel::with_session(defaults, tempfile::tempdir()?, "garden", 1)?;
    inherited.inspector = true;
    inherited.click("Search properties");
    inherited.replace_text("gameplay text");
    assert!(
        inherited
            .find_position("Gameplay text comes from Project Default UI.")
            .is_some()
    );
    assert!(inherited.find_position(scope).is_none());
    assert!(inherited.find_position("game/banner").is_some());
    assert!(inherited.find_position("Use scene attachment").is_some());
    assert!(inherited.find_position("Apply binding").is_none());
    assert_eq!(inherited.editor.session.manifest_json()?, before);
    Ok(())
}

#[test]
fn linked_widget_reports_saved_override_scope_in_inspector_and_hierarchy() -> Result<()> {
    let original = linked_project()?;
    let source = AssetId::parse("ui/source")?;
    let mut panel = WidgetPanel::with_session(
        EditSession::read_manifest(original.as_slice())?,
        tempfile::tempdir()?,
        "courtyard",
        1,
    )?;
    panel.inspector = true;
    panel.context.enable_accesskit();
    assert!(panel.find_position("Inherited").is_some());
    assert!(panel.find_position(SCENE_NOTICE).is_some());
    assert!(!panel.editor.session.is_dirty());

    panel.click("Keep going");
    panel.replace_text("Take the trail");
    panel.press(egui::Key::Enter);
    assert!(panel.find_position("Override").is_some());
    assert!(panel.find_position("Inherited").is_none());
    let edited = panel.editor.session.manifest_json()?;
    assert_ne!(edited, original);
    assert_eq!(
        panel
            .editor
            .session
            .project()
            .runtime_ui(&source)
            .unwrap()
            .nodes[0]
            .text,
        "Keep going"
    );
    panel.undo()?;
    assert!(panel.find_position("Inherited").is_some());
    assert_eq!(panel.editor.session.manifest_json()?, original);
    panel.editor.apply_edit(EditCommand::Redo {})?;
    assert!(panel.find_position("Override").is_some());

    let mut reopened = WidgetPanel::with_session(
        EditSession::read_manifest(edited.as_slice())?,
        tempfile::tempdir()?,
        "garden",
        1,
    )?;
    reopened.inspector = true;
    reopened.context.enable_accesskit();
    assert!(reopened.find_position(SCENE_NOTICE).is_some());
    assert!(reopened.find_position("Override").is_some());
    reopened.hierarchy = true;
    let output = reopened.draw(Vec::new());
    let update = output.platform_output.accesskit_update.unwrap();
    assert!(update.nodes.iter().any(|(_, node)| {
        node.label() == Some("Take the trail (Override linked component trail-label)")
    }));
    reopened.hierarchy = false;
    reopened.click("Actions");
    reopened.click("Reset component overrides");
    assert!(reopened.find_position("Inherited").is_some());
    assert_eq!(reopened.editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn linked_widget_script_name_reports_and_preserves_scene_scope() -> Result<()> {
    let original = linked_project()?;
    let document = AssetId::parse("ui/trail-hud")?;
    let mut panel = WidgetPanel::with_session(
        EditSession::read_manifest(original.as_slice())?,
        tempfile::tempdir()?,
        "courtyard",
        1,
    )?;
    panel.inspector = true;
    panel.context.enable_accesskit();
    panel.click("Search properties");
    panel.replace_text("script name");
    assert!(panel.find_position(SCENE_NOTICE).is_some());
    assert!(panel.position(SCRIPT_NOTICE).y < panel.position("Script name").y);
    let tree = panel
        .draw(Vec::new())
        .platform_output
        .accesskit_update
        .unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == egui::accesskit::Role::TextInput
            && node
                .description()
                .is_some_and(|text| text.starts_with(SCRIPT_NOTICE))
    }));

    let shared = serde_json::to_value(
        panel
            .editor
            .session
            .project()
            .runtime_ui(&document)
            .unwrap(),
    )?;
    panel.click("e.g. health-bar");
    panel.replace_text("courtyard-pause");
    panel.press(egui::Key::Enter);
    let edited = panel.editor.session.manifest_json()?;
    let reopened = EditSession::read_manifest(edited.as_slice())?;
    for session in [&panel.editor.session, &reopened] {
        assert_eq!(
            session
                .inspect_scene("courtyard")?
                .scene
                .script_widget_name(1),
            Some("courtyard-pause")
        );
        assert_eq!(
            session.inspect_scene("garden")?.scene.script_widget_name(1),
            None
        );
        assert_eq!(
            serde_json::to_value(session.project().runtime_ui(&document).unwrap())?,
            shared
        );
    }
    panel.undo()?;
    assert_eq!(panel.editor.session.manifest_json()?, original);

    let mut defaults = reopened;
    defaults.execute(EditCommand::SetDefaultRuntimeUi {
        source_scene: Some("courtyard".into()),
    })?;
    defaults.execute(EditCommand::SetSceneRuntimeUiMode {
        scene: "garden".into(),
        mode: zeph_render::RuntimeUiMode::Inherit,
    })?;
    let mut inherited = WidgetPanel::with_session(defaults, tempfile::tempdir()?, "garden", 1)?;
    inherited.inspector = true;
    inherited.click("Search properties");
    inherited.replace_text("script name");
    assert!(inherited.position(INHERITED_SCRIPT_NOTICE).y < inherited.position("Script name").y);
    assert!(inherited.find_position("courtyard-pause").is_some());
    assert!(inherited.find_position("Use scene attachment").is_some());
    assert!(inherited.find_position(SCRIPT_NOTICE).is_none());
    assert!(inherited.find_position("e.g. health-bar").is_none());
    Ok(())
}
