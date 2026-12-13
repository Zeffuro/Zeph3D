use super::{EditSession, Result, WidgetPanel, egui};
use serde_json::json;

fn shared_button() -> Result<EditSession> {
    let scene = |id, title| {
        json!({
            "id": id, "title": title, "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": []},
            "runtime_ui": {"document": "ui/shared", "font": "texture/canvas-font"}
        })
    };
    let manifest = serde_json::to_vec(&json!({
        "version": 1, "title": "Lantern Trail", "default_scene": "garden",
        "scenes": [scene("garden", "Signal Garden"), scene("courtyard", "Lantern Courtyard")],
        "runtime_ui_overrides": {
            "ui/shared": {"schema_version": 3, "nodes": [
                {"id": 11, "layer": "pause", "kind": {"type":"button", "intent":"resume"},
                 "text": "Continue the trail"}
            ]}
        }
    }))?;
    EditSession::read_manifest(manifest.as_slice())
}

#[test]
fn compact_widget_inspector_keeps_the_shared_caption_legible() -> Result<()> {
    let mut panel =
        WidgetPanel::with_session(shared_button()?, tempfile::tempdir()?, "garden", 11)?;
    panel.inspector = true;
    panel.screen_size = egui::vec2(96.0, 156.0);
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    for scale in [1.25, 1.5, 2.0] {
        panel.context.set_pixels_per_point(scale);
        let frame = panel.draw(vec![]);
        let heading = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Continue the trail" => Some((
                    &t.galley,
                    s.clip_rect.contains_rect(t.visual_bounding_rect()),
                )),
                _ => None,
            })
            .expect("visible heading");
        assert!(heading.1 && !heading.0.elided, "caption at {scale}x");
        assert_eq!(panel.clipped_positions("Shared", true).len(), 1);
    }
    Ok(())
}

#[test]
fn compact_widget_inspector_scrolls_to_the_text_field() -> Result<()> {
    let mut panel =
        WidgetPanel::with_session(shared_button()?, tempfile::tempdir()?, "garden", 11)?;
    panel.inspector = true;
    panel.screen_size = egui::vec2(96.0, 156.0);
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    panel.context.set_pixels_per_point(2.0);
    let before = panel.editor.session.manifest_json()?;
    let mut seen = [false; 3];
    for _ in 0..10 {
        for (i, label) in ["Search properties", "Actions", "Text"]
            .into_iter()
            .enumerate()
        {
            seen[i] |= !panel.clipped_positions(label, true).is_empty();
        }
        if seen.iter().all(|visible| *visible) {
            break;
        }
        panel.draw(vec![
            egui::Event::PointerMoved(egui::pos2(45.0, 110.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -1.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            },
        ]);
    }
    assert_eq!(seen, [true; 3]);
    assert_eq!(panel.editor.session.manifest_json()?, before);
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn compact_widget_inspector_resize_keeps_an_unfinished_caption() -> Result<()> {
    let mut panel =
        WidgetPanel::with_session(shared_button()?, tempfile::tempdir()?, "garden", 11)?;
    panel.inspector = true;
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    panel.click("Continue the trail");
    panel.replace_text("Halfway");
    let focus = panel
        .context
        .memory(|m| m.focused())
        .expect("editing caption");
    for size in [egui::vec2(96.0, 156.0), egui::vec2(640.0, 900.0)] {
        panel.screen_size = size;
        panel.draw(vec![]);
        assert_eq!(panel.clipped_positions("Halfway", true).len(), 1);
        assert_eq!(panel.saved().text, "Continue the trail");
        assert_eq!(panel.context.memory(|m| m.focused()), Some(focus));
        assert!(!panel.editor.session.can_undo());
    }
    panel.replace_text("Keep walking");
    panel.press(egui::Key::Enter);
    assert_eq!(panel.saved().text, "Keep walking");
    panel.undo()?;
    assert_eq!(panel.saved().text, "Continue the trail");
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn compact_widget_inspector_tab_reveals_the_caption_and_search() -> Result<()> {
    let mut panel =
        WidgetPanel::with_session(shared_button()?, tempfile::tempdir()?, "garden", 11)?;
    panel.inspector = true;
    panel.screen_size = egui::vec2(96.0, 156.0);
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    panel.draw(vec![]);
    let mut reached = false;
    for _ in 0..10 {
        panel.press(egui::Key::Tab);
        panel.draw(vec![]);
        panel.draw(vec![]);
        let focus = panel.context.memory(|m| m.focused()).expect("Tab focus");
        let response = panel.context.read_response(focus).unwrap();
        assert!(
            response.interact_rect.contains(response.rect.center()),
            "{response:?}"
        );
        if panel
            .editor
            .ui_authoring
            .draft
            .as_ref()
            .unwrap()
            .active_input
            == Some(focus)
        {
            reached = true;
            break;
        }
    }
    assert!(reached);
    panel.replace_text("Walk on");
    panel.press(egui::Key::Enter);
    assert_eq!(panel.saved().text, "Walk on");
    panel.undo()?;
    assert_eq!(panel.saved().text, "Continue the trail");
    Ok(())
}
