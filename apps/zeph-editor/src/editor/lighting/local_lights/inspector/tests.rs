use std::path::Path;

use anyhow::Result;
use eframe::egui::{self, Event, Pos2, RawInput, Rect, Shape, vec2};
use zeph_render::editing::EditSession;

use super::Editor;
use crate::editor::actions::{REDO, UNDO};

#[test]
fn attached_light_inspector_applies_only_its_draft_and_undoes_in_one_step() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&root)?, &root, None);
    let scene_id = "attached-light-workshop";
    editor.select(scene_id.to_owned());
    let scene = crate::editor::scene_entities(&editor.session, scene_id).unwrap();
    assert!(
        editor
            .entities
            .select_entity(scene_id, scene, Some("point-anchor"), false)
    );

    let before = editor.local_lights().unwrap().to_vec();
    let revision = editor.session.revision();
    editor
        .local_light_draft
        .value(scene_id, revision, || before.clone())[2]
        .intensity = 0.0;

    let context = egui::Context::default();
    let initial = draw(&mut editor, &context, Vec::new());
    assert!(position(&initial, "Local position").is_some());
    let spot = position(&initial, "Spot").expect("light kind control");
    let draft = draw(&mut editor, &context, click(spot));
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.local_lights().unwrap(), before.as_slice());

    let apply = position(&draft, "Apply lights").expect("apply button");
    draw(&mut editor, &context, click(apply));
    let mut after = before.clone();
    after[1].spot = Some(super::super::default_spot_cone());
    assert_eq!(editor.local_lights().unwrap(), after.as_slice());
    assert_eq!(editor.entities.selected(), Some("point-anchor"));
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.local_lights().unwrap(), before.as_slice());
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.local_lights().unwrap(), after.as_slice());
    Ok(())
}

fn draw(editor: &mut Editor, context: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    context.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(335.0, 1000.0))),
            events,
            ..Default::default()
        },
        |ui| editor.attached_light_inspector(ui),
    )
}

fn click(pos: Pos2) -> Vec<Event> {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![Event::PointerMoved(pos), button(true), button(false)]
}

fn position(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
    fn find(shape: &Shape, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|clipped| find(&clipped.shape, label))
}
