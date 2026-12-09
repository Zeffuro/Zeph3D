use super::{EditCommand, EditSession, Layer, Result, RuntimeUiEdit, WidgetPanel, egui};
use serde_json::json;
use zeph_asset::AssetId;

const SCENE_NOTICE: &str = "Edits to this instance apply in 2 scenes.";

#[test]
fn linked_widget_reports_saved_override_scope_in_inspector_and_hierarchy() -> Result<()> {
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
            page: Layer::Pause,
            parent: None,
        },
    })?;
    let original = session.manifest_json()?;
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
