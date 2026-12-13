use super::*;
use crate::editor::play::{Command, Mode};
use zeph_input::{
    Action, ActionName, ActionState, Binding, Context, Control, InputFrame, MouseControl,
};
use zeph_render::editing::{EditCommand, EditSession};

const SCENE: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"workshop",
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],"projection":"orthographic",
        "geometry":{"type":"entities","entities":[{"id":"actor","name":"Actor","components":[
            {"type":"zeph/character-body-2d","version":1},
            {"type":"zeph/circle-collider-2d","version":1},
            {"type":"zeph/top-down-movement","version":1}
        ]}]}}]
}"#;

fn key(logical: Key, physical: Key, modifiers: Modifiers, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: logical,
        physical_key: Some(physical),
        pressed,
        repeat: false,
        modifiers,
    }
}

fn frame(ctx: &egui::Context, editor: &mut Editor, events: Vec<egui::Event>) -> Result<bool> {
    editor.use_synthetic_game_input();
    let mut used = false;
    let mut sampled = Ok(());
    let modifiers = events
        .iter()
        .rev()
        .find_map(|event| match event {
            egui::Event::Key { modifiers, .. } => Some(*modifiers),
            _ => None,
        })
        .unwrap_or_default();
    let _ = ctx.run_ui(
        egui::RawInput {
            events,
            modifiers,
            ..Default::default()
        },
        |ui| {
            editor.validate_game_input_capture(ui.ctx(), true);
            used = editor.handle_play_shortcut_before_input(ui.ctx());
            if editor.play.active() {
                let view = ui.allocate_response(egui::vec2(80.0, 50.0), egui::Sense::click());
                view.request_focus();
                sampled = editor.game_view_input(ui, &view);
            }
            if !used {
                editor.handle_shortcut(ui.ctx());
            }
        },
    );
    sampled?;
    Ok(used)
}

fn tick_action(editor: &Editor, action: Action) -> Result<ActionState> {
    let frame: InputFrame =
        serde_json::from_value(editor.inspect_game_input()["last_tick"].clone())?;
    let player = &frame.players[0];
    Ok(ActionState {
        held: player.held(action),
        pressed: player.pressed(action),
        released: player.released(action),
    })
}

#[test]
fn play_shortcuts_pause_step_and_stop_before_focused_game_input() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut editor =
        Editor::from_session(EditSession::read_manifest(SCENE)?, directory.path(), None);
    let ctx = egui::Context::default();
    editor.change_play(Command::Start)?;
    frame(&ctx, &mut editor, Vec::new())?;
    assert!(editor.game_input_captured(&ctx));

    let wrong = Modifiers::CTRL | Modifiers::COMMAND | Modifiers::SHIFT;
    assert!(!frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::F5, Key::F5, wrong, true),
            key(Key::F5, Key::F5, Modifiers::NONE, false),
            key(Key::F7, Key::F7, Modifiers::NONE, true),
            key(Key::F7, Key::F7, Modifiers::NONE, false),
        ]
    )?);
    assert!(editor.play.mode() == Mode::Playing);
    assert!(editor.error.is_none());

    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::F6, Key::F6, Modifiers::NONE, true),
            key(Key::F6, Key::F6, Modifiers::NONE, false),
        ]
    )?);
    assert!(editor.play.mode() == Mode::Paused && editor.game_input_captured(&ctx));
    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::F7, Key::F7, Modifiers::NONE, true),
            key(Key::F7, Key::F7, Modifiers::NONE, false),
        ]
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 1);
    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::F5, Key::F5, Modifiers::SHIFT, true),
            key(Key::F5, Key::F5, Modifiers::NONE, false),
        ]
    )?);
    assert!(editor.play.mode() == Mode::Editing);
    assert!(!editor.game_input_captured(&ctx));
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn play_step_observes_named_action_edges_in_event_order() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut editor =
        Editor::from_session(EditSession::read_manifest(SCENE)?, directory.path(), None);
    let ctx = egui::Context::default();
    let name = ActionName::new("vault")?;
    let action = Action::Named(name);
    let mut map = editor.session.project().input_map().clone();
    map.named_actions.push(name);
    map.bindings.push(Binding {
        action,
        context: Context::Gameplay,
        control: Control::Keyboard(zeph_input::Key::B),
        modifiers: zeph_input::Modifiers::default(),
    });
    map.bindings.push(Binding {
        action,
        context: Context::Gameplay,
        control: Control::Keyboard(zeph_input::Key::C),
        modifiers: zeph_input::Modifiers {
            shift: true,
            ..Default::default()
        },
    });
    editor.session.execute(EditCommand::SetInputMap { map })?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    frame(&ctx, &mut editor, Vec::new())?;
    assert!(editor.game_input_captured(&ctx));

    let vault = |pressed| key(Key::Y, Key::B, Modifiers::NONE, pressed);
    let step = |pressed| key(Key::F7, Key::F7, Modifiers::NONE, pressed);
    let last_tick = |editor: &Editor| tick_action(editor, action);
    assert!(frame(
        &ctx,
        &mut editor,
        vec![vault(true), vault(false), step(true), step(false)],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 1);
    let first = last_tick(&editor)?;
    assert!(first.pressed && first.released && !first.held);

    assert!(frame(
        &ctx,
        &mut editor,
        vec![step(true), step(false), vault(true)],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 2);
    let second = last_tick(&editor)?;
    assert!(!second.pressed && !second.released && !second.held);

    assert!(frame(
        &ctx,
        &mut editor,
        vec![step(true), vault(false), step(false)],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 3);
    let third = last_tick(&editor)?;
    assert!(third.pressed && !third.released && third.held);

    assert!(frame(&ctx, &mut editor, vec![step(true), step(false)])?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 4);
    let fourth = last_tick(&editor)?;
    assert!(!fourth.pressed && fourth.released && !fourth.held);

    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::F7, Key::B, Modifiers::NONE, true),
            key(Key::F7, Key::B, Modifiers::NONE, false),
            step(true),
            step(false),
        ],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 5);
    let conflicting = last_tick(&editor)?;
    assert!(conflicting.pressed && conflicting.released && !conflicting.held);

    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::C, Key::C, Modifiers::SHIFT, true),
            step(true),
            key(Key::C, Key::C, Modifiers::NONE, false),
            step(false),
        ],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 6);
    let modified = last_tick(&editor)?;
    assert!(modified.pressed && modified.released && !modified.held);

    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            vault(true),
            key(Key::F1, Key::F1, Modifiers::SHIFT, true),
            key(Key::F1, Key::F1, Modifiers::NONE, false),
            step(true),
            step(false),
            vault(false),
        ],
    )?);
    assert!(!editor.game_input_captured(&ctx));
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 7);
    assert_eq!(last_tick(&editor)?, ActionState::default());

    frame(&ctx, &mut editor, Vec::new())?;
    assert!(editor.game_input_captured(&ctx));
    assert!(!frame(
        &ctx,
        &mut editor,
        vec![
            vault(true),
            step(true),
            egui::Event::WindowFocused(false),
            vault(false),
            step(false),
        ],
    )?);
    assert!(!editor.game_input_captured(&ctx));
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 7);
    Ok(())
}

#[test]
fn two_step_presses_sample_the_key_tap_between_them() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut editor =
        Editor::from_session(EditSession::read_manifest(SCENE)?, directory.path(), None);
    let ctx = egui::Context::default();
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    frame(&ctx, &mut editor, Vec::new())?;
    assert!(editor.game_input_captured(&ctx));

    let step = |pressed| key(Key::F7, Key::F7, Modifiers::NONE, pressed);
    let right = |pressed| key(Key::D, Key::D, Modifiers::NONE, pressed);
    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            step(true),
            step(false),
            right(true),
            right(false),
            step(true),
            step(false),
        ],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 2);
    let action = tick_action(&editor, Action::MoveRight)?;
    assert!(action.pressed && action.released && !action.held);

    let click = |pressed| egui::Event::PointerButton {
        pos: egui::pos2(30.0, 30.0),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            step(true),
            step(false),
            click(true),
            click(false),
            step(true),
            step(false),
        ],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 3);
    Ok(())
}

#[test]
fn play_step_observes_wheel_pulses_on_their_own_ticks() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut editor =
        Editor::from_session(EditSession::read_manifest(SCENE)?, directory.path(), None);
    let ctx = egui::Context::default();
    let mut map = editor.session.project().input_map().clone();
    for (action, control) in [
        (Action::MoveRight, MouseControl::WheelUp),
        (Action::MoveLeft, MouseControl::WheelDown),
    ] {
        map.bindings.push(Binding {
            action,
            context: Context::Gameplay,
            control: Control::Mouse(control),
            modifiers: zeph_input::Modifiers::default(),
        });
    }
    editor.session.execute(EditCommand::SetInputMap { map })?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    frame(&ctx, &mut editor, Vec::new())?;
    frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(egui::pos2(30.0, 30.0))],
    )?;
    assert!(editor.game_input_captured(&ctx));

    let wheel = |y| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, y),
        modifiers: Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    };
    let step = |pressed| key(Key::F7, Key::F7, Modifiers::NONE, pressed);
    assert!(frame(
        &ctx,
        &mut editor,
        vec![wheel(1.0), step(true), step(false), wheel(-1.0)],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 1);
    let up = tick_action(&editor, Action::MoveRight)?;
    assert!(up.pressed && up.released && !up.held);
    assert_eq!(
        tick_action(&editor, Action::MoveLeft)?,
        ActionState::default()
    );

    assert!(frame(&ctx, &mut editor, vec![step(true), step(false)])?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 2);
    let down = tick_action(&editor, Action::MoveLeft)?;
    assert!(down.pressed && down.released && !down.held);
    assert_eq!(
        tick_action(&editor, Action::MoveRight)?,
        ActionState::default()
    );

    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            egui::Event::PointerMoved(egui::pos2(300.0, 300.0)),
            wheel(1.0),
            step(true),
            step(false),
        ],
    )?);
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 3);
    assert_eq!(
        tick_action(&editor, Action::MoveRight)?,
        ActionState::default()
    );
    Ok(())
}

#[test]
fn rebound_play_stop_preserves_game_chord_and_release() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut editor =
        Editor::from_session(EditSession::read_manifest(SCENE)?, directory.path(), None);
    let ctx = egui::Context::default();
    let mut map = editor.session.project().input_map().clone();
    map.bindings.push(Binding {
        action: Action::MoveRight,
        context: Context::Gameplay,
        control: Control::Keyboard(zeph_input::Key::F5),
        modifiers: zeph_input::Modifiers {
            shift: true,
            ..Default::default()
        },
    });
    editor.session.execute(EditCommand::SetInputMap { map })?;
    editor
        .keymap
        .set_binding(PLAY_STOP.into(), "Shift+F9".into())?;
    editor.change_play(Command::Start)?;
    frame(&ctx, &mut editor, Vec::new())?;
    assert!(editor.game_input_captured(&ctx));
    assert!(!frame(
        &ctx,
        &mut editor,
        vec![key(Key::F9, Key::F5, Modifiers::SHIFT, true),]
    )?);
    let pending = |editor: &Editor| -> Result<_> {
        let frame: InputFrame =
            serde_json::from_value(editor.inspect_game_input()["pending"].clone())?;
        Ok(frame.players[0].clone())
    };
    assert!(pending(&editor)?.held(Action::MoveRight));
    assert!(!frame(
        &ctx,
        &mut editor,
        vec![key(Key::F9, Key::F5, Modifiers::NONE, false),]
    )?);
    let released = pending(&editor)?;
    assert!(!released.held(Action::MoveRight) && released.released(Action::MoveRight));
    assert!(editor.play.active());

    assert!(frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::F9, Key::F9, Modifiers::SHIFT, true),
            key(Key::F9, Key::F9, Modifiers::NONE, false),
        ]
    )?);
    assert!(!editor.play.active());
    editor.keymap.set_binding(PLAY_STOP.into(), String::new())?;
    editor.change_play(Command::Start)?;
    frame(&ctx, &mut editor, Vec::new())?;
    assert!(!frame(
        &ctx,
        &mut editor,
        vec![
            key(Key::F9, Key::F9, Modifiers::SHIFT, true),
            key(Key::F9, Key::F9, Modifiers::NONE, false),
        ]
    )?);
    assert!(editor.play.active());
    Ok(())
}

#[test]
fn play_shortcut_leaves_earlier_pointer_input_to_the_view() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut editor =
        Editor::from_session(EditSession::read_manifest(SCENE)?, directory.path(), None);
    let ctx = egui::Context::default();
    editor.change_play(Command::Start)?;
    let pointer = egui::Event::PointerButton {
        pos: egui::pos2(30.0, 30.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    };
    let stop = key(Key::F5, Key::F5, Modifiers::SHIFT, true);
    for (events, should_stop) in [
        (vec![pointer.clone(), stop.clone()], false),
        (vec![stop, pointer], true),
    ] {
        let _ = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                assert_eq!(
                    editor.handle_play_shortcut_before_input(ui.ctx()),
                    should_stop
                );
            },
        );
        assert_eq!(editor.play.active(), !should_stop);
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![key(Key::F5, Key::F5, Modifiers::NONE, false)],
                ..Default::default()
            },
            |_| {},
        );
    }
    Ok(())
}
