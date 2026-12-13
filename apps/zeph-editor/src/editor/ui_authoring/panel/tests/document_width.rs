use super::{EditSession, Result, WidgetPanel, egui};
use egui::accesskit::{Action, ActionRequest, Role, TreeId};
use serde_json::json;

#[test]
fn narrow_selectors_keep_caption_words_intact() {
    let context = egui::Context::default();
    for scale in [1.25, 1.5, 2.0] {
        context.set_pixels_per_point(scale);
        for caption in ["Automatic", "Document default (HUD)", "Fit to reference"] {
            let frame = context.run_ui(Default::default(), |ui| {
                ui.set_max_width(84.0);
                let label = ui.label("Choice");
                crate::editor::ui_authoring::inspector::selector(
                    ui,
                    "choice",
                    label.id,
                    caption,
                    |_| {},
                );
            });
            let rows = frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == caption => Some(
                        text.galley
                            .rows
                            .iter()
                            .map(|row| row.text())
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                })
                .expect("painted selector");
            let wrapped = rows.join(" ");
            assert!(
                wrapped.split_whitespace().eq(caption.split_whitespace()),
                "{caption} at {scale}: {rows:?}"
            );
        }
    }
}

#[test]
fn shared_document_selectors_fit_and_scene_startup_stays_local() -> Result<()> {
    let document = "ui/shared-lantern-courtyard-navigation-and-pause-menu";
    let scene = |id| {
        json!({
            "id": id, "title": id, "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": []},
            "runtime_ui": {"document": document, "font": "texture/canvas-font"}
        })
    };
    let manifest = serde_json::to_vec(&json!({
        "version": 1, "title": "Shared menu", "default_scene": "courtyard",
        "scenes": [scene("courtyard"), scene("garden")],
        "runtime_ui_overrides": {
            (document): {"schema_version": 3, "reference_resolution": [960, 540], "nodes": [{
                "id": 11, "layer": "pause", "kind": {"type": "label"}, "text": "Paused"
            }]}
        }
    }))?;

    for width in [98.0, 190.0, 254.0, 400.0] {
        let session = EditSession::read_manifest(manifest.as_slice())?;
        let mut panel = WidgetPanel::with_session(session, tempfile::tempdir()?, "courtyard", 11)?;
        panel.editor.select_ui_widget(None)?;
        panel.inspector_width = Some(width);
        panel.screen_size.y = 1600.0;
        panel.context.enable_accesskit();
        panel
            .context
            .all_styles_mut(|style| style.animation_time = 0.0);
        let revision = panel.editor.session.revision();
        let history = panel.editor.session.undo_history().count();
        let before = panel.editor.inspect_ui_authoring()?;
        assert_eq!(before["startup_page"], "hud");
        assert!(before["document"].is_object());
        panel.draw(vec![]);
        let frame = panel.draw(vec![]);
        let tree = frame.platform_output.accesskit_update.unwrap();
        let mut selectors = Vec::new();
        for (name, value) in [
            ("UI scaling", "Fit to reference"),
            ("Document startup page", "HUD"),
            ("Initial focus", "Automatic"),
            ("This scene starts on", "Document default (HUD)"),
        ] {
            let (id, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Label && node.value() == Some(name))
                .unwrap_or_else(|| panic!("Missing {name} label"));
            let (selector, combo) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::ComboBox && node.labelled_by().contains(id))
                .unwrap_or_else(|| panic!("Missing {name} selector"));
            assert_eq!(combo.value(), Some(value));
            selectors.push((name, *selector));
            let bounds = combo.bounds().unwrap();
            assert!(
                bounds.x1 <= f64::from(panel.screen_size.x),
                "{name} at {width}: {bounds:?}"
            );
        }
        for text in [
            document.to_owned(),
            format!("Scene UI attachment ({document})"),
        ] {
            assert!(
                !panel.clipped_positions(&text, true).is_empty(),
                "{text} at {width}"
            );
        }
        assert_eq!(panel.editor.session.revision(), revision);
        assert_eq!(panel.editor.session.undo_history().count(), history);
        panel.click("Document default (HUD)");
        panel.click("Pause");
        let state = panel.editor.inspect_ui_authoring()?;
        assert_eq!(state["startup_page"], "pause");
        assert_eq!(state["document"], before["document"]);
        assert_eq!(panel.editor.session.undo_history().count(), history + 1);
        panel.undo()?;
        assert_eq!(panel.editor.inspect_ui_authoring()?["startup_page"], "hud");
        panel.screen_size.y = 185.0;
        panel.draw(vec![]);
        for (name, id) in selectors {
            panel.draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: None,
            })]);
            for _ in 0..24 {
                panel.draw(vec![]);
            }
            let frame = panel.draw(vec![]);
            let tree = frame.platform_output.accesskit_update.unwrap();
            assert_eq!(tree.focus, id, "{name}");
            let (_, combo) = tree.nodes.iter().find(|(node, _)| *node == id).unwrap();
            let bounds = combo.bounds().unwrap();
            assert!(
                bounds.y0 >= 0.0 && bounds.y1 <= f64::from(panel.screen_size.y),
                "{name} did not scroll into view at {width}: {bounds:?}"
            );
        }
    }
    Ok(())
}
