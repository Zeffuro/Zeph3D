use std::path::Path;

use serde_json::json;
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers};
use zeph_render::editing::EditSession;

use super::*;
use crate::editor::{
    actions::{FOLLOW_LIVE_SCENE, OPEN_LAST_PLAYED_SCENE, REDO, UNDO},
    play::Command,
    profiler::LogLocation,
};

fn paused_actor(path: &Path, authored: &str, live: &str) -> Result<Editor> {
    let scene = |id| {
        json!({"id":id,"title":id,"background":[0,0,0],"projection":"orthographic",
        "geometry":{"type":"entities","entities":[
            {"id":"group","name":"Group","transform":{"translation":[10,0,0]}},
            {"id":"actor","name":"Actor","parent":"group","components":[
                {"type":"zeph/character-body-2d","version":1},
                {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
                {"type":"zeph/top-down-movement","version":1,"fields":{"speed":3.0}}
            ]}
        ]}})
    };
    let manifest = json!({"version":1,"title":"Trial","default_scene":"first",
        "scenes":[scene("first"),scene("second")]});
    let session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let mut editor = Editor::from_session(session, path, None);
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Stop)?;
    editor.activate_scene_tab("second".into())?;
    editor.select_console_entity(LogLocation {
        scene: "second".into(),
        entity: authored.into(),
    })?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    editor.select_play_entity(Some(live), false)?;
    editor.game_input_event(Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 1,
        },
        control: Control::Keyboard(Key::D),
        pressed: true,
        modifiers: Modifiers::default(),
    })?;
    editor.change_play(Command::Advance { ticks: 12 })?;
    Ok(editor)
}

#[test]
fn position_dialog_selects_only_changes_in_the_visible_selection() -> Result<()> {
    for (authored, live) in [("actor", "group"), ("group", "actor")] {
        let folder = tempfile::tempdir()?;
        let mut editor = paused_actor(folder.path(), authored, live)?;
        for expected in [live, authored, live] {
            editor.open_play_position_dialog()?;
            let play = editor.play.session.as_mut().unwrap();
            let dialog = play.position_dialog.take().unwrap();
            assert_eq!(dialog.changes.positions.len(), 1);
            assert_eq!(dialog.selected.contains("actor"), expected == "actor");
            editor.invoke_action(FOLLOW_LIVE_SCENE, None)?;
        }
        assert!(!editor.session.is_dirty());
        assert!(!editor.session.can_undo());
    }
    Ok(())
}

#[test]
fn applying_positions_remembers_the_played_scene_only_after_success() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let mut editor = paused_actor(folder.path(), "group", "actor")?;
    let original = editor.session.manifest_json()?;
    let actor = ["actor".to_owned()];
    let stale = editor.inspect_play_positions()?;
    editor.change_play(Command::Advance { ticks: 1 })?;
    assert!(editor.apply_play_positions(&stale.sample, &actor).is_err());
    assert_eq!(editor.last_played_scene(), Some("first"));
    assert_eq!(editor.session.manifest_json()?, original);
    let current = editor.inspect_play_positions()?;
    assert_eq!(editor.apply_play_positions(&current.sample, &actor)?, 1);
    let applied = editor.session.manifest_json()?;
    assert_ne!(applied, original);
    assert!(!editor.play.active());
    assert_eq!(editor.entities.selected(), Some("group"));
    editor.activate_scene_tab("first".into())?;
    editor.invoke_action(OPEN_LAST_PLAYED_SCENE, None)?;
    assert_eq!(editor.selected, "second");
    assert_eq!(editor.session.manifest_json()?, applied);
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.session.manifest_json()?, applied);
    Ok(())
}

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
