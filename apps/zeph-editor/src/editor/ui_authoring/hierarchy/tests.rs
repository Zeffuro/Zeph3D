use std::path::Path;

use anyhow::Result;
use serde_json::Value;
use zeph_render::editing::{EditCommand, EditSession};

use crate::editor::Editor;

use super::*;

fn text_center(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    text_position(output, label).unwrap_or_else(|| panic!("Cannot locate {label}"))
}

fn text_position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .rev()
        .find_map(|shape| find(&shape.shape, label).filter(|pos| shape.clip_rect.contains(*pos)))
}

fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    button(pos, egui::PointerButton::Primary, pressed)
}

fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn runtime_ui_scene_hierarchy_scrolls_and_selects_a_previously_clipped_widget() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.set_ui_preview(None)?;
    for index in 0..18 {
        let entity = serde_json::from_value(serde_json::json!({
            "id": format!("scenery-{index}"),
            "name": format!("Scenery {index}"),
        }))?;
        editor.apply_edit(EditCommand::CreateEntity {
            scene: "title-screen".into(),
            entity,
        })?;
    }
    editor.entities.clear_selection();
    let revision = editor.session.revision();
    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(440.0, 340.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    editor.hierarchy(ui);
                });
            },
        )
    };
    let initial = draw(&mut editor, Vec::new());
    let scenery = text_center(&initial, "Scenery 0");
    assert!(text_position(&initial, "Runtime UI").is_none());
    assert!(text_position(&initial, "Quit game").is_none());
    draw(
        &mut editor,
        vec![egui::Event::PointerMoved(scenery), primary(scenery, true)],
    );
    draw(&mut editor, vec![primary(scenery, false)]);
    assert_eq!(editor.entities.selected(), Some("scenery-0"));
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -1400.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    draw(&mut editor, vec![egui::Event::PointerMoved(scenery), wheel]);
    let mut scrolled = draw(&mut editor, Vec::new());
    for _ in 0..5 {
        if text_position(&scrolled, "Quit game").is_some() {
            break;
        }
        scrolled = draw(&mut editor, Vec::new());
    }
    let quit = text_center(&scrolled, "Quit game");
    draw(
        &mut editor,
        vec![egui::Event::PointerMoved(quit), primary(quit, true)],
    );
    draw(&mut editor, vec![primary(quit, false)]);
    assert_eq!(editor.inspect_ui_authoring()?["selection"]["widget"], 6);
    assert_eq!(editor.entities.selected(), None);
    assert!(editor.runtime_ui_preview().is_none());
    assert!(editor.ui_inspector_active());
    draw(
        &mut editor,
        vec![egui::Event::Key {
            key: egui::Key::Home,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(editor.entities.selected(), Some("floor"));
    assert!(editor.selected_ui_widget().is_none());

    let output = draw(&mut editor, Vec::new());
    let filter = text_center(&output, "Filter hierarchy");
    draw(&mut editor, vec![primary(filter, true)]);
    draw(&mut editor, vec![primary(filter, false)]);
    let filtered = draw(&mut editor, vec![egui::Event::Text("button".into())]);
    assert!(text_position(&filtered, "Scenery 0").is_none());
    assert!(text_position(&filtered, "Quit game").is_some());
    assert_eq!(editor.session.revision(), revision);
    Ok(())
}

#[test]
fn runtime_ui_hierarchy_context_creates_a_child_of_the_clicked_container() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.open_ui_authoring()?;
    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.hierarchy(ui);
            },
        )
    };
    let click = |editor: &mut Editor, pos, kind| {
        draw(
            editor,
            vec![egui::Event::PointerMoved(pos), button(pos, kind, true)],
        );
        draw(editor, vec![button(pos, kind, false)])
    };
    let before = editor.inspect_ui_authoring()?;
    let initial = draw(&mut editor, Vec::new());
    let column = text_center(&initial, "Column");
    click(&mut editor, column, egui::PointerButton::Secondary);
    let menu = draw(&mut editor, Vec::new());
    assert!(text_position(&menu, "Add child").is_some());
    let add_button = text_center(&menu, "Button");
    click(&mut editor, add_button, egui::PointerButton::Primary);
    let after = editor.inspect_ui_authoring()?;
    let widget = after["selection"]["widget"].as_u64().unwrap();
    let added = after["document"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == widget)
        .unwrap();
    assert_eq!(added["parent"], 2);
    assert_eq!(added["text"], "BUTTON");
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(
        editor.inspect_ui_authoring()?["document"],
        before["document"]
    );
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_hierarchy_drag_reorders_title_buttons_and_keeps_selection() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.open_ui_authoring()?;
    let before = editor.inspect_ui_authoring()?;
    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.ui_authoring_panel(ui),
        )
    };
    draw(&mut editor, Vec::new());
    let initial = draw(&mut editor, Vec::new());
    let from = text_center(&initial, "Settings");
    let to = text_center(&initial, "Enter workshop") - egui::vec2(0., 4.);
    draw(
        &mut editor,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    draw(&mut editor, vec![egui::Event::PointerMoved(to)]);
    assert_eq!(
        editor.inspect_ui_authoring()?["document"],
        before["document"]
    );
    draw(&mut editor, vec![primary(to, false)]);
    let after = editor.inspect_ui_authoring()?;
    assert!(editor.error.is_none(), "{:?}", editor.error);
    assert_eq!(after["selection"]["widget"], 5);
    assert!(!editor.ui_authoring.show_widget_properties);
    let y = |inspection: &Value, id: u32| {
        inspection["preview"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()["bounds"]["min"][1]
            .as_f64()
            .unwrap()
    };
    assert!(y(&before, 4) < y(&before, 5));
    assert!(y(&after, 5) < y(&after, 4));
    assert_eq!(after["preview"]["focus"], before["preview"]["focus"]);
    editor.apply_edit(EditCommand::Undo {})?;
    let restored = editor.inspect_ui_authoring()?;
    assert_eq!(restored["document"], before["document"]);
    assert_eq!(restored["preview"], before["preview"]);
    assert!(!editor.session.can_undo());
    Ok(())
}
