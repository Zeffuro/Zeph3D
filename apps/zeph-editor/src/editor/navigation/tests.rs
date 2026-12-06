use std::path::Path;

use zeph_render::editing::EditSession;

use super::*;

const START: Pos2 = Pos2::new(120.0, 100.0);
const OUTSIDE: Pos2 = Pos2::new(650.0, 130.0);
const MANIFEST: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"workshop",
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"box","name":"Box","visual":{"type":"cube"}}]}}]
}"#;

fn editor() -> Result<Editor> {
    Ok(Editor::from_session(
        EditSession::read_manifest(MANIFEST)?,
        Path::new("."),
        None,
    ))
}

fn pointer(kind: Gesture, pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: kind.button(),
        pressed,
        modifiers: if kind == Gesture::Orbit && pressed {
            egui::Modifiers::ALT
        } else {
            egui::Modifiers::NONE
        },
    }
}

fn key(key: Key) -> Event {
    key_state(key, true)
}

fn key_state(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn frame(
    editor: &mut Editor,
    ctx: &egui::Context,
    events: Vec<Event>,
    time: f64,
    focused: bool,
) -> Result<bool> {
    Ok(frame_with_modifiers(editor, ctx, events, time, focused, egui::Modifiers::NONE)?.0)
}

fn frame_with_modifiers(
    editor: &mut Editor,
    ctx: &egui::Context,
    events: Vec<Event>,
    time: f64,
    focused: bool,
    modifiers: egui::Modifiers,
) -> Result<(bool, Vec<egui::ViewportCommand>, egui::CursorIcon)> {
    let mut consumed = Ok(false);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(920.0, 650.0),
            )),
            events,
            time: Some(time),
            focused,
            modifiers,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let (_, response) =
                    ui.allocate_exact_size(egui::vec2(480.0, 300.0), egui::Sense::click_and_drag());
                consumed = editor.interact_navigation(ui, &response);
            });
        },
    );
    let commands = std::mem::take(
        &mut output
            .viewport_output
            .get_mut(&egui::ViewportId::ROOT)
            .expect("test viewport")
            .commands,
    );
    Ok((consumed?, commands, output.platform_output.cursor_icon))
}

#[test]
fn navigation_applies_coalesced_drags_and_samples_the_release_position() -> Result<()> {
    let offset = OUTSIDE - START;
    for (kind, command) in [
        (
            Gesture::Orbit,
            CameraCommand::Orbit {
                yaw: -0.008 * offset.x,
                pitch: -0.008 * offset.y,
            },
        ),
        (
            Gesture::Pan,
            CameraCommand::Pan {
                delta: [offset.x * 2.0, offset.y * 2.0],
            },
        ),
        (
            Gesture::Fly,
            CameraCommand::Fly {
                look: [-0.005 * offset.x, -0.005 * offset.y],
                movement: [0.0; 3],
            },
        ),
    ] {
        let mut expected = editor()?;
        expected.navigate(command)?;
        for coalesced in [false, true] {
            let mut editor = editor()?;
            let manifest = editor.session.manifest_json()?;
            let ctx = egui::Context::default();
            frame(&mut editor, &ctx, vec![], 0.0, true)?;
            let mut input = vec![pointer(kind, START, true)];
            if !coalesced {
                assert!(frame(&mut editor, &ctx, input, 0.01, true)?);
                assert!(editor.navigation.capturing());
                input = Vec::new();
            }
            input.extend([
                Event::PointerMoved(OUTSIDE),
                pointer(kind, OUTSIDE, false),
                Event::PointerMoved(egui::pos2(800.0, 450.0)),
            ]);
            let (consumed, commands, _) =
                frame_with_modifiers(&mut editor, &ctx, input, 0.02, true, egui::Modifiers::NONE)?;
            assert!(consumed);
            let grabs: Vec<_> = commands
                .into_iter()
                .filter_map(|command| match command {
                    egui::ViewportCommand::CursorGrab(mode) => Some(mode),
                    _ => None,
                })
                .collect();
            if coalesced {
                assert!(grabs.is_empty());
            } else {
                assert_eq!(grabs, [egui::viewport::CursorGrab::None]);
            }
            assert!(!editor.navigation.capturing());
            assert_eq!(editor.camera_state(), expected.camera_state());
            assert_eq!(editor.session.manifest_json()?, manifest);
            assert!(!editor.session.can_undo());
        }
    }
    Ok(())
}

#[test]
fn fly_releases_on_focus_loss_and_escape_without_reacquiring_a_held_button() -> Result<()> {
    for (focused, cancellation) in [
        (false, vec![Event::WindowFocused(false)]),
        (true, vec![key(Key::Escape)]),
        (
            true,
            vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        ),
    ] {
        let mut editor = editor()?;
        let ctx = egui::Context::default();
        let kind = Gesture::Fly;
        let start = editor.camera_state();
        frame(&mut editor, &ctx, vec![], 0.0, true)?;
        assert!(frame(
            &mut editor,
            &ctx,
            vec![pointer(kind, START, true), key(Key::W)],
            0.01,
            true
        )?);
        assert!(frame(&mut editor, &ctx, vec![], 0.03, true)?);
        let moved = editor.camera_state();
        assert_ne!(moved, start);
        assert!(editor.navigation.capturing());
        let mut cancel = vec![Event::PointerMoved(OUTSIDE)];
        cancel.extend(cancellation);
        let (consumed, commands, _) = frame_with_modifiers(
            &mut editor,
            &ctx,
            cancel,
            0.05,
            focused,
            egui::Modifiers::NONE,
        )?;
        assert!(consumed);
        assert!(commands.contains(&egui::ViewportCommand::CursorGrab(
            egui::viewport::CursorGrab::None
        )));
        assert!(!editor.navigation.capturing());
        assert_eq!(editor.camera_state(), moved);
        assert!(!frame(
            &mut editor,
            &ctx,
            vec![Event::PointerMoved(START)],
            0.07,
            true
        )?);
        assert!(!editor.navigation.capturing());
        assert_eq!(editor.camera_state(), moved);
    }
    Ok(())
}

#[test]
fn navigation_prefers_relative_motion_during_native_grab_and_stops_at_release() -> Result<()> {
    use egui::{ViewportCommand, viewport::CursorGrab};

    let mut actual = editor()?;
    let ctx = egui::Context::default();
    frame(&mut actual, &ctx, vec![], 0.0, true)?;
    let (_, commands, cursor) = frame_with_modifiers(
        &mut actual,
        &ctx,
        vec![pointer(Gesture::Fly, START, true)],
        0.01,
        true,
        egui::Modifiers::NONE,
    )?;
    let expected_grab = if cfg!(any(windows, target_os = "macos")) {
        CursorGrab::Locked
    } else {
        CursorGrab::Confined
    };
    assert!(commands.contains(&ViewportCommand::CursorGrab(expected_grab)));
    assert_eq!(cursor, egui::CursorIcon::Grabbing);

    let (consumed, commands, _) = frame_with_modifiers(
        &mut actual,
        &ctx,
        vec![
            Event::PointerMoved(OUTSIDE),
            Event::MouseMoved(egui::vec2(12.0, -5.0)),
            Event::MouseMoved(egui::vec2(3.0, 3.0)),
            pointer(Gesture::Fly, OUTSIDE, false),
            Event::MouseMoved(egui::vec2(200.0, 200.0)),
        ],
        0.02,
        true,
        egui::Modifiers::NONE,
    )?;
    assert!(consumed);
    assert!(!actual.navigation.capturing());
    assert!(commands.contains(&ViewportCommand::CursorGrab(CursorGrab::None)));

    let mut expected = editor()?;
    expected.navigate(CameraCommand::Fly {
        look: [-0.005 * 15.0, -0.005 * -2.0],
        movement: [0.0; 3],
    })?;
    assert_eq!(actual.camera_state(), expected.camera_state());
    Ok(())
}

#[test]
fn navigation_hides_the_scene_right_drag_cursor_until_release_when_enabled() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(
        root.path().join(".zeph-editor-preferences.json"),
        br#"{"version":1,"hide_scene_rmb_cursor":true}"#,
    )?;
    let mut editor = Editor::from_session(EditSession::read_manifest(MANIFEST)?, root.path(), None);
    let ctx = egui::Context::default();
    frame(&mut editor, &ctx, vec![], 0.0, true)?;
    let run = |editor: &mut Editor, pressed, time| {
        frame_with_modifiers(
            editor,
            &ctx,
            vec![pointer(Gesture::Fly, START, pressed)],
            time,
            true,
            egui::Modifiers::NONE,
        )
    };
    let (_, _, cursor) = run(&mut editor, true, 0.01)?;
    assert_eq!(cursor, egui::CursorIcon::None);
    assert!(editor.navigation.capturing());
    let (_, commands, cursor) = run(&mut editor, false, 0.02)?;
    assert_ne!(cursor, egui::CursorIcon::None);
    assert!(!editor.navigation.capturing());
    assert!(commands.contains(&egui::ViewportCommand::CursorGrab(
        egui::viewport::CursorGrab::None
    )));
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn shifting_during_flight_boosts_normalized_wasd_movement_only_while_held() -> Result<()> {
    let mut editor = editor()?;
    let ctx = egui::Context::default();
    let eye = |editor: &Editor| glam::Vec3::from_array(editor.editor_camera().unwrap().eye());
    let start = eye(&editor);
    frame(&mut editor, &ctx, vec![], 0.0, true)?;
    frame(
        &mut editor,
        &ctx,
        vec![pointer(Gesture::Fly, START, true)],
        0.01,
        true,
    )?;
    assert!(editor.navigation.capturing());
    frame(&mut editor, &ctx, vec![key(Key::W), key(Key::D)], 1.0, true)?;
    assert_eq!(eye(&editor), start);
    frame(&mut editor, &ctx, vec![], 1.02, true)?;
    let regular = eye(&editor);
    frame_with_modifiers(
        &mut editor,
        &ctx,
        vec![],
        1.04,
        true,
        egui::Modifiers::SHIFT,
    )?;
    let boosted = eye(&editor);
    assert!(((regular - start).length() - 0.02 * editor.fly_speed()).abs() < 1e-5);
    assert!(((boosted - regular).length() - FLY_BOOST * (regular - start).length()).abs() < 1e-5);
    frame_with_modifiers(
        &mut editor,
        &ctx,
        vec![key_state(Key::W, false), key_state(Key::D, false)],
        1.06,
        true,
        egui::Modifiers::SHIFT,
    )?;
    assert_eq!(eye(&editor), boosted);
    frame_with_modifiers(
        &mut editor,
        &ctx,
        vec![key(Key::W)],
        2.0,
        true,
        egui::Modifiers::SHIFT,
    )?;
    assert_eq!(eye(&editor), boosted);
    frame(&mut editor, &ctx, vec![], 2.02, true)?;
    let normal_again = eye(&editor);
    assert!(((normal_again - boosted).length() - (regular - start).length()).abs() < 1e-5);
    frame_with_modifiers(
        &mut editor,
        &ctx,
        vec![pointer(Gesture::Fly, START, false)],
        2.04,
        true,
        egui::Modifiers::SHIFT,
    )?;
    assert_eq!(eye(&editor), normal_again);
    Ok(())
}

#[test]
fn alt_secondary_is_available_to_viewport_selection() -> Result<()> {
    for coalesced in [false, true] {
        let mut editor = editor()?;
        let ctx = egui::Context::default();
        let original = editor.camera_state();
        frame(&mut editor, &ctx, vec![], 0.0, true)?;
        let mut events = vec![Event::PointerButton {
            pos: START,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::ALT,
        }];
        let release = pointer(Gesture::Fly, OUTSIDE, false);
        if coalesced {
            events.push(release.clone());
        }
        assert!(!frame(&mut editor, &ctx, events, 0.01, true)?);
        if !coalesced {
            assert!(!frame(&mut editor, &ctx, vec![release], 0.02, true)?);
        }
        assert!(!editor.navigation.capturing());
        assert_eq!(editor.camera_state(), original);
    }
    Ok(())
}
