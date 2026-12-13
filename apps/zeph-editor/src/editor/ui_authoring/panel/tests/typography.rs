use super::{EditSession, Result, WidgetPanel, egui};
use egui::accesskit::{NodeId, Role, TreeUpdate};
use serde_json::json;

#[test]
fn typography_numeric_fields_keep_accessible_names_through_tab() -> Result<()> {
    let scene = |id| {
        json!({
            "id": id, "title": id, "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": []},
            "runtime_ui": {
                "document": "ui/trail-hud", "font": "texture/shaped-ui-font", "shaped_font": true
            }
        })
    };
    let manifest = serde_json::to_vec(&json!({
        "version": 1, "title": "Shared Pause", "default_scene": "courtyard",
        "scenes": [scene("courtyard"), scene("garden")],
        "runtime_ui_overrides": {
            "ui/trail-hud": {"schema_version": 3, "nodes": [{
                "id": 11, "layer": "pause", "kind": {"type": "shaped_label"},
                "text": "Keep going", "font_size": 20.125,
                "text_format": {"letter_spacing": 0.125, "line_spacing": 1.25},
                "text_effects": {
                    "outline": {"width": 1.125, "color": [0, 0, 0, 1]},
                    "shadow": {"offset": [2.125, -1.25], "color": [0, 0, 0, 0.75]}
                }
            }]}
        }
    }))?;

    for width in [400.0, 220.0] {
        let session = EditSession::read_manifest(manifest.as_slice())?;
        let mut panel = WidgetPanel::with_session(session, tempfile::tempdir()?, "courtyard", 11)?;
        panel.inspector_width = Some(width);
        panel.context.enable_accesskit();
        panel.click("Search properties");
        panel.replace_text("font size");
        let before = panel.editor.session.manifest_json()?;
        let widget = panel.saved().clone();
        let revision = panel.editor.session.revision();
        let history = panel.editor.session.undo_history().count();
        let tree = panel.draw(vec![]).platform_output.accesskit_update.unwrap();
        assert!(tree.nodes.iter().any(|(_, node)| {
            node.role() == Role::Button && node.label() == Some("Reset Font size")
        }));
        let expected = [
            ("Font size", 20.125),
            ("Letter spacing", 0.125),
            ("Line spacing", 1.25),
            ("Outline width", 1.125),
            ("Shadow offset X", 2.125),
            ("Shadow offset Y", -1.25),
        ];
        let mut pending = expected
            .map(|(name, value)| {
                let id = find_spinner(&tree, name, value);
                (name, value, id)
            })
            .to_vec();
        for _ in 0..50 {
            panel.press(egui::Key::Tab);
            let tree = panel.draw(vec![]).platform_output.accesskit_update.unwrap();
            if let Some(index) = pending.iter().position(|&(_, _, id)| id == tree.focus) {
                let (name, value, id) = pending.remove(index);
                assert_eq!(find_spinner(&tree, name, value), id);
                if pending.is_empty() {
                    break;
                }
            }
        }
        assert!(
            pending.is_empty(),
            "Tab skipped {pending:?} at {width} points"
        );
        panel.press(egui::Key::Tab);
        assert_eq!(panel.saved().font_size, widget.font_size);
        assert_eq!(panel.saved().text_format, widget.text_format);
        assert_eq!(panel.saved().text_effects, widget.text_effects);
        assert!(
            panel.editor.session.manifest_json()? == before,
            "Tab changed the shared Pause manifest at {width} points"
        );
        assert_eq!(panel.editor.session.revision(), revision);
        assert_eq!(panel.editor.session.undo_history().count(), history);
        assert!(!panel.editor.session.is_dirty());
    }

    Ok(())
}

fn find_spinner(tree: &TreeUpdate, name: &str, value: f64) -> NodeId {
    let row = tree.nodes.iter().find_map(|(id, node)| {
        (node.role() == Role::Label && node.value() == Some(name)).then_some(id)
    });
    tree.nodes
        .iter()
        .find_map(|(id, node)| {
            (node.role() == Role::SpinButton
                && node.numeric_value() == Some(value)
                && (node.label() == Some(name)
                    || row.is_some_and(|row| node.labelled_by().contains(row))))
            .then_some(*id)
        })
        .unwrap_or_else(|| panic!("Missing named {name} control with value {value}"))
}
