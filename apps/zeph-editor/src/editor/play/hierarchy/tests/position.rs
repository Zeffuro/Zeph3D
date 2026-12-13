use super::*;

pub(super) fn assert_compact_inspector(editor: &mut Editor, visible: &[&str]) {
    let context = egui::Context::default();
    let size = egui::vec2(88.0, 170.0);
    let frame = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        },
        |ui| {
            editor.inspector_header(ui);
            assert!(
                ui.available_height() >= 2.0 * ui.spacing().interact_size.y,
                "Only {} points left for authored fields",
                ui.available_height()
            );
        },
    );
    for &label in visible {
        assert!(frame.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Text(text)
                if text.galley.text() == label && item.clip_rect.contains_rect(text.visual_bounding_rect()))
        }), "{label} is clipped");
    }
}

#[test]
fn live_position_tracks_parent_local_motion_without_editing_the_transform() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let project = json!({
        "version":1,"title":"Trial","default_scene":"level",
        "scenes":[{"id":"level","title":"Level","background":[0,0,0],"projection":"orthographic",
            "geometry":{"type":"entities","entities":[
                {"id":"group","name":"Group","transform":{"translation":[10,0,0]}},
                {"id":"actor","name":"Actor","parent":"group","components":[
                    {"type":"zeph/character-body-2d","version":1},
                    {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
                    {"type":"zeph/top-down-movement","version":1,"fields":{"speed":3.0}}
                ]}
            ]}}]
    });
    fs::write(folder.path().join("project.json"), project.to_string())?;
    let session = EditSession::load(folder.path())?;
    let authored = session.manifest_json()?;
    let mut editor = Editor::from_session(session, folder.path(), None);
    let context = egui::Context::default();
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    editor.select_play_entity(Some("actor"), false)?;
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

    let changes = serde_json::to_value(editor.inspect_play_positions()?)?;
    let change = &changes["positions"][0];
    assert_eq!(change["entity"], "actor");
    assert_eq!(change["before"], json!([0.0, 0.0, 0.0]));
    let x = change["after"][0].as_f64().unwrap();
    assert!((0.5..0.7).contains(&x), "{changes}");
    assert_compact_inspector(
        &mut editor,
        &["Local position", &format!("{x:.2}, 0.00, 0.00")],
    );
    let live = inspector_text(&context, &mut editor);
    for label in ["Live", "Local position", &format!("{x:.2}, 0.00, 0.00")] {
        assert!(live.iter().any(|s| s == label), "{live:?}");
    }
    assert_eq!(live.last().map(String::as_str), Some("Authored"));
    editor.select_play_entity(Some("group"), true)?;
    let multiple = inspector_text(&context, &mut editor);
    assert!(!multiple.iter().any(|s| s == "Local position"));
    assert_eq!(multiple.last().map(String::as_str), Some("Authored"));
    editor.change_play(Command::Stop)?;
    assert!(
        !inspector_text(&context, &mut editor)
            .iter()
            .any(|s| s == "Live")
    );
    assert_eq!(editor.session.manifest_json()?, authored);
    assert!(!editor.session.is_dirty());
    Ok(())
}
