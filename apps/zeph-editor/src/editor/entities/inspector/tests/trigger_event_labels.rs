use super::{Key, Replay, SCENE, egui};

#[test]
fn trigger_event_property_names_follow_keyboard_focus_at_both_widths() -> anyhow::Result<()> {
    use egui::accesskit::Role;
    use serde_json::json;

    const VARIABLE: &str = "verbleibende_energie_der_bewaesserungspumpe_im_nordgewaechshaus";
    let manifest = serde_json::to_vec(&json!({
        "version": 1, "title": "Project", "default_scene": SCENE,
        "scenes": [{
            "id": SCENE, "title": "Workshop", "background": [0, 0, 0],
            "geometry": {
                "type": "entities", "gameplay_values": { (VARIABLE): 120 },
                "entities": [{
                    "id": "gate", "name": "Gate", "components": [{
                        "type": "zeph/box-trigger-3d", "version": 1,
                        "fields": { "connections": [{
                            "event": "entered", "variable": VARIABLE, "once": true,
                            "action": { "type": "divide_integer", "divisor": 3 },
                        }] },
                    }],
                }],
            },
        }],
    }))?;

    for width in [400.0, 220.0] {
        let mut replay = Replay::from_manifest(&manifest)?;
        replay.width = width;
        replay.context.enable_accesskit();
        let before = replay.editor.session.manifest_json()?;
        let revision = replay.editor.session.revision();
        let history = replay.editor.session.undo_history().count();
        let frame = replay.draw(vec![]);
        let tree = frame.platform_output.accesskit_update.unwrap();
        let control = |role, name| {
            let (label, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Label && node.value() == Some(name))
                .unwrap_or_else(|| panic!("Missing {name} row at {width} points"));
            tree.nodes
                .iter()
                .find(|(_, node)| node.role() == role && node.labelled_by().contains(label))
                .unwrap_or_else(|| panic!("Missing named {name} control at {width} points"))
        };
        assert_eq!(control(Role::ComboBox, "Event").1.value(), Some("On enter"));
        let (_, variable) = control(Role::ComboBox, "Variable");
        assert_eq!(variable.value(), Some(VARIABLE));
        assert!(variable.bounds().unwrap().x1 <= f64::from(width));
        assert_eq!(control(Role::ComboBox, "Action").1.value(), Some("Divide"));
        let (divisor, value) = control(Role::SpinButton, "Divisor");
        assert_eq!(value.numeric_value(), Some(3.0));
        assert!(tree.nodes.iter().any(|(_, node)| {
            node.role() == Role::CheckBox && node.label() == Some("Once per Play")
        }));

        let focused = |replay: &Replay| {
            replay
                .context
                .memory(|memory| memory.focused().map(|id| id.accesskit_id()))
        };
        for _ in 0..50 {
            if focused(&replay) == Some(*divisor) {
                break;
            }
            replay.press(Key::Tab);
        }
        assert_eq!(
            focused(&replay),
            Some(*divisor),
            "Tab did not reach Divisor"
        );
        let frame = replay.draw(vec![]);
        assert_eq!(
            frame.platform_output.accesskit_update.unwrap().focus,
            *divisor
        );
        replay.press(Key::Tab);
        assert_ne!(
            focused(&replay),
            Some(*divisor),
            "Tab did not leave Divisor"
        );
        assert_eq!(replay.editor.session.manifest_json()?, before);
        assert_eq!(replay.editor.session.revision(), revision);
        assert_eq!(replay.editor.session.undo_history().count(), history);
        assert!(!replay.editor.session.is_dirty());
    }

    Ok(())
}
