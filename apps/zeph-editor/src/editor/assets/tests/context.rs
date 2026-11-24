use zeph_render::editing::EditSession;

use super::*;
use crate::editor::Editor;

#[test]
fn cooked_animation_selection_keeps_rows_stable_and_exposes_the_action_in_details() -> Result<()> {
    let (_guard, _fixture) = asset_fixture()?;
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&project)?, &project, None);
    settle(&mut editor.assets);
    editor
        .assets
        .set_filter("signal-arm".into(), Some(BrowserKind::Animation))?;
    let original = editor.session.manifest_json()?;
    let revision = editor.session.revision();
    let context = egui::Context::default();
    context.all_styles_mut(|style| style.animation_time = 0.0);

    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 320.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| editor.assets_panel(ui));
            },
        )
    };
    let click = |editor: &mut Editor, pos| {
        for pressed in [true, false] {
            let _ = draw(
                editor,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        draw(editor, Vec::new())
    };
    let before = draw(&mut editor, Vec::new());
    let selected = text_pos(&before, "gltf-signal-arm").unwrap();
    let other = text_pos(&before, "signal-arm").unwrap();
    let after = click(&mut editor, selected);
    assert_eq!(
        editor.assets.selected_animation().unwrap().as_str(),
        "anim/gltf-signal-arm"
    );
    assert_eq!(text_pos(&after, "gltf-signal-arm"), Some(selected));
    assert_eq!(text_pos(&after, "signal-arm"), Some(other));
    assert!(text_pos(&after, "Create skinned scene").is_none());
    assert_eq!(editor.session.revision(), revision);

    editor.assets.details_open = true;
    let _ = draw(&mut editor, Vec::new());
    let _ = draw(&mut editor, Vec::new());
    let details = draw(&mut editor, Vec::new());
    assert!(text_pos(&details, "Create skinned scene").is_some());
    assert_eq!(text_pos(&details, "signal-arm"), Some(other));
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

fn text_pos(frame: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(children) => children.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    frame
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, label))
}
