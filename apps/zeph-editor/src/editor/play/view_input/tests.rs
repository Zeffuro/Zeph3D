use std::path::Path;

use super::*;
use crate::editor::play::Command;
use egui::{Event, Key, Modifiers, ViewportCommand, pos2, vec2, viewport::CursorGrab as GrabMode};
use zeph_input::{Action, Binding, Context, Control, InputFrame, MouseControl};
use zeph_render::editing::{EditCommand, EditSession};

const INSIDE: egui::Pos2 = pos2(110.0, 100.0);
const OUTSIDE: egui::Pos2 = pos2(680.0, 325.0);

fn editor(bind_right_button: bool) -> Result<Editor> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&path)?, &path, None);
    if bind_right_button {
        let mut map = editor.session.project().input_map().clone();
        map.bindings.push(Binding {
            action: Action::MoveRight,
            context: Context::Gameplay,
            control: Control::Mouse(MouseControl::Right),
            modifiers: Default::default(),
        });
        editor.session.execute(EditCommand::SetInputMap { map })?;
    }
    editor.select("character-course".into());
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    Ok(editor)
}

fn frame(
    editor: &mut Editor,
    ctx: &egui::Context,
    focused: bool,
    events: Vec<Event>,
) -> Result<Vec<GrabMode>> {
    let mut result = Ok(());
    let output = ctx.run_ui(
        egui::RawInput {
            focused,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(720.0, 480.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                editor.validate_game_input_capture(ui.ctx(), true);
                let view = ui.allocate_response(vec2(480.0, 300.0), egui::Sense::click_and_drag());
                result = editor.game_view_input(ui, &view);
            });
        },
    );
    result?;
    Ok(output.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .iter()
        .filter_map(|command| match command {
            ViewportCommand::CursorGrab(mode) => Some(*mode),
            _ => None,
        })
        .collect())
}

fn button(pos: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: ORBIT_BUTTON,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn camera(editor: &Editor) -> [f32; 3] {
    editor
        .play
        .session
        .as_ref()
        .unwrap()
        .renderer
        .character_snapshot()
        .unwrap()
        .camera_eye
}

#[test]
fn play_camera_drag_uses_relative_motion_until_the_matching_release() -> Result<()> {
    let ctx = egui::Context::default();
    let mut actual = editor(false)?;
    frame(&mut actual, &ctx, true, vec![])?;
    let commands = frame(&mut actual, &ctx, true, vec![button(INSIDE, true)])?;
    let expected_grab = if cfg!(target_os = "macos") {
        GrabMode::Locked
    } else {
        GrabMode::Confined
    };
    assert_eq!(commands, [expected_grab]);
    assert!(actual.game_camera_dragging());

    frame(
        &mut actual,
        &ctx,
        true,
        vec![
            Event::PointerMoved(OUTSIDE),
            Event::MouseMoved(vec2(12.0, -5.0)),
            Event::PointerGone,
        ],
    )?;
    assert!(actual.game_camera_dragging());
    let commands = frame(
        &mut actual,
        &ctx,
        true,
        vec![
            Event::MouseMoved(vec2(3.0, 5.0)),
            button(OUTSIDE, false),
            Event::MouseMoved(vec2(200.0, 200.0)),
        ],
    )?;
    assert_eq!(commands, [GrabMode::None]);
    assert!(!actual.game_camera_dragging());
    actual.change_play(Command::Step)?;

    let mut expected = editor(false)?;
    expected.change_game_view(ViewCommand::Orbit {
        yaw: -0.18,
        pitch: 0.0,
    })?;
    expected.change_play(Command::Step)?;
    assert!(
        (glam::Vec3::from(camera(&actual)) - glam::Vec3::from(camera(&expected))).length() < 1e-5
    );
    Ok(())
}

fn disable_camera_capture(editor: &mut Editor) -> Result<()> {
    editor.change_play(Command::Stop)?;
    let scene = editor.selected.clone();
    let mut config = editor
        .session
        .inspect_scene(&scene)?
        .scene
        .entities()
        .and_then(|entities| entities.character.clone())
        .unwrap();
    config.camera.look.capture_on_drag = false;
    editor.apply_edit(EditCommand::SetCharacter {
        scene,
        character: Some(Box::new(config)),
    })?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    Ok(())
}

#[test]
fn play_camera_drag_uses_absolute_motion_without_a_grab_when_disabled() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(false)?;
    disable_camera_capture(&mut editor)?;
    let initial = camera(&editor);
    frame(&mut editor, &ctx, true, vec![])?;
    assert!(frame(&mut editor, &ctx, true, vec![button(INSIDE, true)])?.is_empty());
    assert!(editor.game_camera_dragging());
    assert!(
        frame(
            &mut editor,
            &ctx,
            true,
            vec![button(INSIDE + vec2(15.0, 0.0), false), Event::PointerGone]
        )?
        .is_empty()
    );
    assert!(!editor.game_camera_dragging());
    editor.change_play(Command::Step)?;
    assert_ne!(camera(&editor), initial);
    Ok(())
}

#[test]
fn play_camera_drag_releases_when_absolute_position_is_lost() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(false)?;
    disable_camera_capture(&mut editor)?;
    frame(&mut editor, &ctx, true, vec![])?;
    frame(&mut editor, &ctx, true, vec![button(INSIDE, true)])?;
    assert!(editor.game_camera_dragging());

    frame(
        &mut editor,
        &ctx,
        true,
        vec![
            Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(1),
                phase: egui::TouchPhase::End,
                pos: INSIDE,
                force: None,
            },
            Event::PointerGone,
        ],
    )?;
    assert!(editor.game_camera_dragging());

    frame(
        &mut editor,
        &ctx,
        true,
        vec![Event::PointerGone, Event::PointerMoved(OUTSIDE)],
    )?;
    assert!(!editor.game_camera_dragging());
    frame(&mut editor, &ctx, true, vec![Event::PointerMoved(INSIDE)])?;
    assert!(!editor.game_camera_dragging());
    frame(&mut editor, &ctx, true, vec![button(INSIDE, true)])?;
    assert!(editor.game_camera_dragging());
    frame(
        &mut editor,
        &ctx,
        true,
        vec![
            Event::PointerGone,
            Event::PointerMoved(INSIDE),
            button(INSIDE, true),
        ],
    )?;
    assert!(editor.game_camera_dragging());
    Ok(())
}

#[test]
fn play_camera_drag_cancels_on_escape_and_blur_until_a_fresh_press() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(false)?;
    frame(&mut editor, &ctx, true, vec![])?;
    for (focused, cancel) in [
        (
            true,
            Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ),
        (false, Event::WindowFocused(false)),
    ] {
        frame(&mut editor, &ctx, true, vec![button(INSIDE, true)])?;
        assert!(editor.game_camera_dragging());
        let commands = frame(
            &mut editor,
            &ctx,
            focused,
            vec![cancel, Event::MouseMoved(vec2(30.0, 0.0))],
        )?;
        assert_eq!(commands, [GrabMode::None]);
        frame(
            &mut editor,
            &ctx,
            true,
            vec![Event::MouseMoved(vec2(40.0, 0.0))],
        )?;
        assert!(!editor.game_camera_dragging());
        frame(&mut editor, &ctx, true, vec![button(INSIDE, false)])?;
    }
    frame(&mut editor, &ctx, true, vec![button(INSIDE, true)])?;
    assert!(editor.game_camera_dragging());
    Ok(())
}

#[test]
fn play_camera_drag_leaves_bound_right_button_to_gameplay() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(true)?;
    frame(&mut editor, &ctx, true, vec![])?;
    let commands = frame(
        &mut editor,
        &ctx,
        true,
        vec![
            button(INSIDE, true),
            Event::PointerMoved(OUTSIDE),
            Event::MouseMoved(vec2(30.0, 0.0)),
        ],
    )?;
    assert!(commands.is_empty() && !editor.game_camera_dragging());
    editor.change_play(Command::Step)?;
    let actions: InputFrame =
        serde_json::from_value(editor.inspect_game_input()["last_tick"].clone())?;
    assert!(
        actions.players[0].pressed(Action::MoveRight) && actions.players[0].held(Action::MoveRight)
    );
    Ok(())
}
