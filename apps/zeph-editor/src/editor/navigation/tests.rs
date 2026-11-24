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
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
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
    let mut consumed = Ok(false);
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(920.0, 650.0),
            )),
            events,
            time: Some(time),
            focused,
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
    consumed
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
            assert!(frame(&mut editor, &ctx, input, 0.02, true)?);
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
    for focused in [false, true] {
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
        cancel.push(if focused {
            key(Key::Escape)
        } else {
            Event::WindowFocused(false)
        });
        assert!(frame(&mut editor, &ctx, cancel, 0.05, focused)?);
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
