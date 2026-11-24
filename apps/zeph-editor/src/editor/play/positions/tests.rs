use std::path::Path;

use zeph_render::editing::EditSession;

use super::*;
use crate::editor::play::Command;

#[test]
fn position_dialog_releases_capture_and_blocks_touch_to_the_game_view() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&path)?, &path, None);
    editor.select("character-course".into());
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;

    let ctx = egui::Context::default();
    let frame = |editor: &mut Editor, finger| -> Result<()> {
        let mut result = Ok(());
        let _ = ctx.run_ui(
            egui::RawInput {
                focused: true,
                events: vec![egui::Event::Touch {
                    device_id: egui::TouchDeviceId(0),
                    id: egui::TouchId(finger),
                    phase: egui::TouchPhase::Start,
                    pos: egui::pos2(100.0, 100.0),
                    force: None,
                }],
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let (_, response) = ui.allocate_exact_size(
                        egui::vec2(480.0, 300.0),
                        egui::Sense::click_and_drag(),
                    );
                    result = editor.game_view_input(ui, &response);
                });
            },
        );
        result
    };

    frame(&mut editor, 1)?;
    assert!(editor.game_input_captured(&ctx));
    editor.open_play_position_dialog()?;
    assert!(!editor.game_input_captured(&ctx));
    frame(&mut editor, 2)?;
    assert!(!editor.game_input_captured(&ctx));
    assert!(
        editor
            .play
            .session
            .as_ref()
            .unwrap()
            .position_dialog
            .is_some()
    );
    assert!(!editor.session.is_dirty());
    Ok(())
}
