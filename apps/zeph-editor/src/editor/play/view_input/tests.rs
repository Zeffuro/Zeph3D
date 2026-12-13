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
    let mut map = editor.session.project().input_map().clone();
    map.bindings
        .retain(|binding| !matches!(binding.control, Control::Gamepad(_)));
    if bind_right_button {
        map.bindings.push(Binding {
            action: Action::MoveRight,
            context: Context::Gameplay,
            control: Control::Mouse(MouseControl::Right),
            modifiers: Default::default(),
        });
    }
    editor.session.execute(EditCommand::SetInputMap { map })?;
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
                let (rect, _) = ui.allocate_exact_size(vec2(480.0, 300.0), egui::Sense::hover());
                let view = editor.viewport_image_response(ui, rect);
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

fn click_view(editor: &mut Editor, ctx: &egui::Context) -> Result<()> {
    let press = |pressed| Event::PointerButton {
        pos: INSIDE,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        editor,
        ctx,
        true,
        vec![Event::PointerMoved(INSIDE), press(true), press(false)],
    )?;
    assert!(editor.game_input_captured(ctx));
    Ok(())
}

fn check_inactive_view(editor: &mut Editor, ctx: &egui::Context) -> Result<()> {
    let key = |pressed| Event::Key {
        key: Key::W,
        physical_key: Some(Key::W),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(editor, ctx, true, vec![key(true), key(false)])?;
    editor.change_play(Command::Step)?;
    let actions: InputFrame =
        serde_json::from_value(editor.inspect_game_input()["last_tick"].clone())?;
    assert!(!actions.players[0].pressed(Action::MoveForward));
    assert!(!editor.game_input_captured(ctx));
    Ok(())
}

#[test]
fn play_activation_does_not_survive_stop() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(false)?;
    frame(&mut editor, &ctx, true, vec![])?;
    click_view(&mut editor, &ctx)?;
    editor.change_play(Command::Stop)?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    check_inactive_view(&mut editor, &ctx)?;
    click_view(&mut editor, &ctx)?;
    Ok(())
}

#[test]
fn play_activation_requires_a_new_press_after_focus_loss() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(false)?;
    frame(&mut editor, &ctx, true, vec![])?;
    click_view(&mut editor, &ctx)?;
    frame(&mut editor, &ctx, false, vec![Event::WindowFocused(false)])?;
    frame(&mut editor, &ctx, true, vec![Event::WindowFocused(true)])?;
    check_inactive_view(&mut editor, &ctx)?;
    frame(&mut editor, &ctx, true, vec![button(INSIDE, true)])?;
    assert!(editor.game_input_captured(&ctx) && editor.game_camera_dragging());
    Ok(())
}

#[test]
fn play_activation_ignores_keyboard_clicks_on_return() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(false)?;
    frame(&mut editor, &ctx, true, vec![])?;
    for key in [Key::Space, Key::Enter] {
        click_view(&mut editor, &ctx)?;
        frame(&mut editor, &ctx, false, vec![Event::WindowFocused(false)])?;
        let event = |pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut editor,
            &ctx,
            true,
            vec![Event::WindowFocused(true), event(true), event(false)],
        )?;
        assert!(!editor.game_input_captured(&ctx), "{key:?}");
    }
    Ok(())
}

#[test]
fn play_activation_cannot_finish_a_click_started_before_blur() -> Result<()> {
    let ctx = egui::Context::default();
    let mut editor = editor(false)?;
    frame(&mut editor, &ctx, true, vec![])?;
    let press = |pressed| Event::PointerButton {
        pos: INSIDE,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &mut editor,
        &ctx,
        true,
        vec![Event::PointerMoved(INSIDE), press(true)],
    )?;
    assert!(editor.game_input_captured(&ctx));
    frame(&mut editor, &ctx, false, vec![Event::WindowFocused(false)])?;
    frame(
        &mut editor,
        &ctx,
        true,
        vec![Event::WindowFocused(true), press(false)],
    )?;
    assert!(!editor.game_input_captured(&ctx));
    click_view(&mut editor, &ctx)?;
    Ok(())
}

#[test]
fn play_activation_samples_only_keys_after_the_press() -> Result<()> {
    for (button, blur) in [
        (PointerButton::Primary, false),
        (PointerButton::Primary, true),
        (PointerButton::Secondary, false),
        (PointerButton::Secondary, true),
    ] {
        let ctx = egui::Context::default();
        let mut editor = editor(false)?;
        frame(&mut editor, &ctx, true, vec![])?;
        if blur {
            click_view(&mut editor, &ctx)?;
            frame(&mut editor, &ctx, false, vec![Event::WindowFocused(false)])?;
        }
        let key = |key, pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut editor,
            &ctx,
            true,
            vec![
                Event::WindowFocused(true),
                key(Key::W, true),
                key(Key::W, false),
                Event::PointerMoved(INSIDE),
                Event::PointerButton {
                    pos: INSIDE,
                    button,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                key(Key::D, true),
            ],
        )?;
        editor.change_play(Command::Step)?;
        let actions: InputFrame =
            serde_json::from_value(editor.inspect_game_input()["last_tick"].clone())?;
        assert!(actions.players[0].pressed(Action::MoveRight));
        assert!(
            !actions.players[0].pressed(Action::MoveForward),
            "{button:?} blur={blur}"
        );
    }
    Ok(())
}

#[test]
fn play_activation_across_travel_respects_pending_focus_loss() -> Result<()> {
    for blur in [true, false] {
        let ctx = egui::Context::default();
        let mut editor = editor(false)?;
        editor.change_play(Command::Stop)?;
        editor.select("title-screen".into());
        editor.change_play(Command::Start)?;
        frame(&mut editor, &ctx, true, vec![])?;
        click_view(&mut editor, &ctx)?;
        if blur {
            frame(&mut editor, &ctx, false, vec![Event::WindowFocused(false)])?;
        }
        editor.runtime_ui_command(zeph_ui::menu::Command::Activate)?;
        assert_eq!(
            editor.play.session.as_ref().unwrap().scene,
            editor
                .session
                .project()
                .scene_index(Some("player-settings"))?
        );
        frame(&mut editor, &ctx, true, vec![])?;
        assert_eq!(editor.game_input_captured(&ctx), !blur);
    }
    Ok(())
}

fn camera_after_relative_mouse_drag() -> Result<[f32; 3]> {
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
    Ok(camera(&actual))
}

fn camera_after_direct_orbit() -> Result<[f32; 3]> {
    let mut expected = editor(false)?;
    expected.change_game_view(ViewCommand::Orbit {
        yaw: -0.18,
        pitch: 0.0,
    })?;
    expected.change_play(Command::Step)?;
    Ok(camera(&expected))
}

#[test]
fn play_camera_drag_uses_relative_motion_until_the_matching_release() -> Result<()> {
    let actual = glam::Vec3::from(camera_after_relative_mouse_drag()?);
    let expected = glam::Vec3::from(camera_after_direct_orbit()?);
    assert!((actual - expected).length() < 1e-5);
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
