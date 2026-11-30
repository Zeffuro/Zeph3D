use zeph_input::{
    Action, ActionMap, Binding, Context, Control, Device, DeviceKind, Event, GamepadControl, Key,
    Modifiers, Router, TouchControl,
};

const KEYBOARD: Device = Device {
    kind: DeviceKind::Keyboard,
    id: 0,
};
const PAD: Device = Device {
    kind: DeviceKind::Gamepad,
    id: 0,
};
const TOUCH: Device = Device {
    kind: DeviceKind::Touch,
    id: u8::MAX,
};
const LEFT: Control = Control::Keyboard(Key::A);
const PAD_LEFT: Control = Control::Gamepad(GamepadControl::Left);
const TOUCH_LEFT: Control = Control::Touch(TouchControl::Left);

fn button(device: Device, control: Control, pressed: bool) -> Event {
    Event::Button {
        device,
        control,
        pressed,
        modifiers: Modifiers::default(),
    }
}

fn context(context: Context) -> Event {
    Event::SetContext { context }
}

#[test]
fn extended_keys_resolve_chords_without_losing_low_word_keys() -> anyhow::Result<()> {
    let mut map = ActionMap::default();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let extended = Key::F35;
    for (context, action, modifiers) in [
        (Context::Gameplay, Action::Jump, Modifiers::default()),
        (Context::Gameplay, Action::Ability, shift),
        (Context::Menu, Action::Confirm, Modifiers::default()),
    ] {
        map.bindings.push(Binding {
            action,
            context,
            control: Control::Keyboard(extended),
            modifiers,
        });
    }
    let map: ActionMap = serde_json::from_value(serde_json::to_value(&map)?)?;
    let mut router = Router::new(&map)?;
    router.keyboard_button(Key::A, true, Modifiers::default())?;
    router.keyboard_button(extended, true, Modifiers::default())?;
    assert!(router.pending().players[0].held(Action::MoveLeft));
    assert!(router.next_tick().players[0].held(Action::Jump));

    router.keyboard_modifiers(shift)?;
    let frame = router.next_tick();
    let actions = &frame.players[0];
    assert!(actions.held(Action::MoveLeft) && actions.released(Action::Jump));
    assert!(actions.pressed(Action::Ability) && actions.held(Action::Ability));

    router.event(context(Context::Menu))?;
    router.keyboard_modifiers(Modifiers::default())?;
    router.keyboard_button(extended, true, Modifiers::default())?;
    assert_eq!(router.pending().players[0], Default::default());
    router.keyboard_button(extended, false, Modifiers::default())?;
    router.keyboard_button(extended, true, Modifiers::default())?;
    assert!(router.next_tick().players[0].pressed(Action::Confirm));
    router.event(Event::Disconnect { device: KEYBOARD })?;
    assert!(router.next_tick().players[0].released(Action::Confirm));
    assert_eq!(router.next_tick().players[0], Default::default());
    Ok(())
}

#[test]
fn camera_directions_follow_actions_and_rearm_after_menu() {
    let mut router = Router::new(&ActionMap::default()).unwrap();
    let look = Control::Gamepad(GamepadControl::LookRight);
    let forward = Control::Gamepad(GamepadControl::Up);
    router.event(button(PAD, look, true)).unwrap();
    router.event(button(PAD, forward, true)).unwrap();
    let active = &router.next_tick().players[0];
    assert_eq!(active.camera(), [1.0, 0.0, 0.0]);
    assert_eq!(active.movement(), [0.0, -1.0]);

    router.event(context(Context::Menu)).unwrap();
    router.event(button(PAD, look, false)).unwrap();
    router.event(button(PAD, look, true)).unwrap();
    assert_eq!(router.next_tick().players[0].camera(), [0.0; 3]);
    router.event(context(Context::Gameplay)).unwrap();
    assert_eq!(router.next_tick().players[0].camera(), [0.0; 3]);

    router.event(button(PAD, look, false)).unwrap();
    router.event(button(PAD, look, true)).unwrap();
    let zoom = Control::Keyboard(Key::U);
    router.event(button(KEYBOARD, zoom, true)).unwrap();
    router.event(button(KEYBOARD, zoom, false)).unwrap();
    assert_eq!(router.next_tick().players[0].camera(), [1.0, 0.0, -1.0]);
    assert_eq!(router.next_tick().players[0].camera(), [1.0, 0.0, 0.0]);
    router.event(Event::Disconnect { device: PAD }).unwrap();
    assert_eq!(router.next_tick().players[0].camera(), [0.0; 3]);
}

#[test]
fn keyboard_pad_and_touch_replay_the_same_short_tap() {
    let map = ActionMap::default();
    for (device, control) in [(KEYBOARD, LEFT), (PAD, PAD_LEFT), (TOUCH, TOUCH_LEFT)] {
        let mut router = Router::new(&map).unwrap();
        router.event(button(device, control, true)).unwrap();
        router.event(button(device, control, true)).unwrap();
        router.event(button(device, control, false)).unwrap();
        router.event(button(device, control, false)).unwrap();
        let pending = router.pending();
        assert_eq!(router.pending(), pending);
        assert_eq!(router.next_tick(), pending);
        assert_eq!(
            serde_json::to_value(&pending).unwrap()["players"][0],
            serde_json::json!({"held": [], "pressed": ["move_left"], "released": ["move_left"]})
        );
        let actions = &pending.players[0];
        assert!(actions.pressed(Action::MoveLeft));
        assert!(actions.released(Action::MoveLeft));
        assert!(!actions.held(Action::MoveLeft));
        assert_eq!(actions.movement(), [-1.0, 0.0]);
        assert_eq!(router.next_tick().players[0].movement(), [0.0, 0.0]);
        assert!(!router.pending().players[0].released(Action::MoveLeft));
    }
}

#[test]
fn project_actions_preserve_live_edges_across_controls_and_recordings() -> anyhow::Result<()> {
    let name = zeph_input::ActionName::new("signal_beacon")?;
    let action = Action::Named(name);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let keyboard = Binding {
        action,
        context: Context::Gameplay,
        control: LEFT,
        modifiers: shift,
    };
    let pad = Binding {
        control: PAD_LEFT,
        modifiers: Modifiers::default(),
        ..keyboard
    };
    let mut map = ActionMap::default();
    map.named_actions.push(name);
    map.bindings.extend([keyboard, pad]);
    map.bindings.retain(|binding| {
        binding.control != PAD_LEFT
            || binding.context != Context::Gameplay
            || binding.action == action
    });
    let mut router = Router::new(&map)?;
    router.keyboard_button(Key::A, true, shift)?;
    router.keyboard_button(Key::A, false, shift)?;
    let tap = router.next_tick();
    let state = &tap.players[0];
    assert!(state.pressed(action) && state.released(action) && !state.held(action));
    assert!(!state.pressed(Action::MoveLeft));
    let wire = serde_json::to_value(&tap)?;
    assert_eq!(
        wire["players"][0]["pressed"],
        serde_json::json!([{"named":"signal_beacon"}])
    );
    assert_eq!(tap, serde_json::from_value(wire)?);
    assert!(!tap.without_edges().has_named_actions());

    router.keyboard_button(Key::A, true, shift)?;
    router.event(button(PAD, PAD_LEFT, true))?;
    assert!(router.next_tick().players[0].pressed(action));
    router.keyboard_button(Key::A, false, shift)?;
    let overlap = router.next_tick();
    assert!(overlap.players[0].held(action) && !overlap.players[0].released(action));
    router.event(button(PAD, PAD_LEFT, false))?;
    assert!(router.next_tick().players[0].released(action));
    assert!(!router.next_tick().has_named_actions());

    assert_eq!(map, serde_json::from_value(serde_json::to_value(&map)?)?);
    map.named_actions.push(name);
    assert!(map.validate().is_err());
    map.named_actions.clear();
    assert!(map.validate().is_err());
    assert!(zeph_input::ActionName::new("move_left").is_err());
    Ok(())
}

#[test]
fn project_actions_resolve_across_slot_words() -> anyhow::Result<()> {
    let mut map = ActionMap::default();
    map.named_actions = (0..256)
        .map(|index| zeph_input::ActionName::new(&format!("action_{index:03}")))
        .collect::<Result<_, _>>()?;
    let controls = [Key::F9, Key::F10, Key::F11];
    let actions = [47, 48, 255].map(|index| Action::Named(map.named_actions[index]));
    map.bindings.extend(
        controls
            .into_iter()
            .zip(actions)
            .map(|(key, action)| Binding {
                action,
                context: Context::Gameplay,
                control: Control::Keyboard(key),
                modifiers: Modifiers::default(),
            }),
    );
    let mut router = Router::new(&map)?;
    for key in controls {
        router.keyboard_button(key, true, Modifiers::default())?;
    }
    let pressed = router.next_tick();
    for action in actions {
        assert!(pressed.players[0].pressed(action) && pressed.players[0].held(action));
    }
    for key in controls {
        router.keyboard_button(key, false, Modifiers::default())?;
    }
    let released = router.next_tick();
    for action in actions {
        assert!(released.players[0].released(action) && !released.players[0].held(action));
    }
    assert!(!router.next_tick().has_named_actions());
    Ok(())
}

#[test]
fn gamepad_physical_bindings_override_only_the_selected_default_source() -> anyhow::Result<()> {
    use GamepadControl::*;

    let mut map = ActionMap::default();
    let name = zeph_input::ActionName::new("signal")?;
    let signal = Action::Named(name);
    map.named_actions.push(name);
    for physical in [DpadLeft, ButtonB, LeftStickClick] {
        map.bindings.push(Binding {
            action: signal,
            context: Context::Gameplay,
            control: Control::Gamepad(physical),
            modifiers: Modifiers::default(),
        });
    }
    let mut router = Router::new(&map)?;
    for (control, expected, disallowed) in [
        (DpadLeft, signal, Action::MoveLeft),
        (LeftStickLeft, Action::MoveLeft, signal),
        (Left, Action::MoveLeft, signal),
        (ButtonB, signal, Action::Cancel),
        (Start, Action::Cancel, signal),
        (LeftStickClick, signal, Action::Confirm),
    ] {
        router.event(button(PAD, Control::Gamepad(control), true))?;
        let active = router.next_tick();
        assert!(active.players[0].pressed(expected), "{control:?}");
        assert!(!active.players[0].held(disallowed), "{control:?}");
        router.event(button(PAD, Control::Gamepad(control), false))?;
        assert!(
            router.next_tick().players[0].released(expected),
            "{control:?}"
        );
    }
    router.event(context(Context::Menu))?;
    router.event(button(PAD, Control::Gamepad(ButtonB), true))?;
    let menu = router.next_tick();
    assert!(menu.players[0].pressed(Action::Cancel));
    assert!(!menu.players[0].pressed(signal));
    Ok(())
}

#[test]
fn simultaneous_sources_hold_until_the_last_source_releases() {
    let mut router = Router::new(&ActionMap::default()).unwrap();
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    assert!(router.next_tick().players[0].pressed(Action::MoveLeft));
    router.event(button(PAD, PAD_LEFT, true)).unwrap();
    router.event(button(KEYBOARD, LEFT, false)).unwrap();
    let overlapping = &router.next_tick().players[0];
    assert!(overlapping.held(Action::MoveLeft));
    assert!(!overlapping.pressed(Action::MoveLeft));
    assert!(!overlapping.released(Action::MoveLeft));
    router.event(Event::Disconnect { device: PAD }).unwrap();
    let unplugged = &router.next_tick().players[0];
    assert!(unplugged.released(Action::MoveLeft));
    assert!(!unplugged.held(Action::MoveLeft));
    router.event(Event::Disconnect { device: PAD }).unwrap();
    assert!(!router.next_tick().players[0].released(Action::MoveLeft));
}

#[test]
fn context_changes_drop_pending_actions_and_require_physical_release() {
    let mut router = Router::new(&ActionMap::default()).unwrap();
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    router.event(context(Context::Menu)).unwrap();
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    let menu = router.next_tick();
    assert_eq!(menu.context, Context::Menu);
    assert_eq!(menu.players[0], Default::default());
    router.event(button(KEYBOARD, LEFT, false)).unwrap();
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    router.event(context(Context::Menu)).unwrap();
    assert!(router.next_tick().players[0].pressed(Action::MoveLeft));
    router.event(context(Context::Gameplay)).unwrap();
    assert_eq!(router.next_tick().players[0], Default::default());
    let space = Control::Keyboard(Key::Space);
    router.event(button(KEYBOARD, space, true)).unwrap();
    assert!(!router.next_tick().players[0].pressed(Action::Confirm));
    router.event(context(Context::Menu)).unwrap();
    router.event(button(KEYBOARD, space, false)).unwrap();
    router.event(button(KEYBOARD, space, true)).unwrap();
    assert!(router.next_tick().players[0].pressed(Action::Confirm));
}

#[test]
fn focus_clear_preserves_other_sources_and_per_player_assignments() {
    let mut router = Router::new(&ActionMap::default()).unwrap();
    let keyboard_synthetic = Device { id: 42, ..KEYBOARD };
    router
        .event(Event::Assign {
            device: KEYBOARD,
            player: 3,
        })
        .unwrap();
    let reset = Control::Keyboard(Key::R);
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    router.event(button(KEYBOARD, LEFT, false)).unwrap();
    router.event(button(KEYBOARD, reset, true)).unwrap();
    router
        .event(button(keyboard_synthetic, LEFT, true))
        .unwrap();
    router.event(button(TOUCH, TOUCH_LEFT, true)).unwrap();
    router.clear_device(KEYBOARD);
    let frame = router.next_tick();
    assert!(frame.players[0].pressed(Action::MoveLeft));
    assert!(frame.players[0].held(Action::MoveLeft));
    assert_eq!(frame.players[3], Default::default());

    router.event(button(KEYBOARD, reset, true)).unwrap();
    assert!(router.next_tick().players[3].pressed(Action::Reset));
    router.clear();
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    assert!(router.next_tick().players[3].pressed(Action::MoveLeft));
    router
        .event(Event::Assign {
            device: KEYBOARD,
            player: 2,
        })
        .unwrap();
    assert_eq!(
        router.next_tick().players,
        zeph_input::InputFrame::default().players
    );
    router.event(button(KEYBOARD, LEFT, false)).unwrap();
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    assert!(router.next_tick().players[2].held(Action::MoveLeft));
}

#[test]
fn chord_priority_tracks_modifier_changes_on_held_keys() {
    let plain = Binding {
        action: Action::MoveLeft,
        context: Context::Gameplay,
        control: LEFT,
        modifiers: Modifiers::default(),
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let map = ActionMap {
        bindings: vec![
            Binding {
                action: Action::Reset,
                modifiers: shift,
                ..plain
            },
            plain,
        ],
        named_actions: Vec::new(),
    };
    let mut router = Router::new(&map).unwrap();
    router.event(button(KEYBOARD, LEFT, true)).unwrap();
    assert!(router.next_tick().players[0].held(Action::MoveLeft));
    router
        .event(Event::Modifiers {
            device: KEYBOARD,
            modifiers: shift,
        })
        .unwrap();
    let shifted = &router.next_tick().players[0];
    assert!(!shifted.held(Action::MoveLeft));
    assert!(shifted.released(Action::MoveLeft));
    assert!(shifted.pressed(Action::Reset));
    assert!(shifted.held(Action::Reset));
    router
        .event(Event::Button {
            device: KEYBOARD,
            control: LEFT,
            pressed: true,
            modifiers: shift,
        })
        .unwrap();
    assert!(!router.next_tick().players[0].pressed(Action::Reset));
    router
        .event(Event::Modifiers {
            device: KEYBOARD,
            modifiers: Modifiers::default(),
        })
        .unwrap();
    let plain = &router.next_tick().players[0];
    assert!(plain.released(Action::Reset));
    assert!(plain.pressed(Action::MoveLeft));
}

#[test]
fn malformed_maps_and_events_fail_before_applying_state() {
    let map = ActionMap::default();
    assert!(map.is_default());
    assert_eq!(
        serde_json::from_str::<ActionMap>(&serde_json::to_string(&map).unwrap()).unwrap(),
        map
    );
    assert!(serde_json::from_str::<ActionMap>(r#"{"bindings":[{"action":"reset","context":"gameplay","control":{"keyboard":"unknown"}}]}"#).is_err());
    let event: Event = serde_json::from_str(r#"{"type":"button","device":{"kind":"keyboard","id":0},"control":{"keyboard":"a"},"pressed":true}"#).unwrap();
    assert_eq!(event, button(KEYBOARD, LEFT, true));

    let plain = map.bindings[0];
    let shift = Binding {
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        ..plain
    };
    let control = Binding {
        action: Action::Reset,
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        ..plain
    };
    let both = Binding {
        modifiers: Modifiers {
            shift: true,
            control: true,
            ..Modifiers::default()
        },
        ..plain
    };
    assert!(
        ActionMap {
            bindings: vec![shift, control, both],
            named_actions: Vec::new(),
        }
        .validate()
        .is_ok()
    );
    for bad in [
        vec![
            plain,
            Binding {
                action: Action::Reset,
                ..plain
            },
        ],
        vec![shift, control],
        vec![Binding {
            control: PAD_LEFT,
            ..shift
        }],
        vec![plain; 257],
    ] {
        let invalid = ActionMap {
            bindings: bad,
            named_actions: Vec::new(),
        };
        assert!(Router::new(&invalid).is_err());
        assert!(
            serde_json::from_str::<ActionMap>(&serde_json::to_string(&invalid).unwrap()).is_err()
        );
    }
    let mut router = Router::new(&map).unwrap();
    router.event(event).unwrap();
    let pending = router.pending();
    for invalid in [
        button(KEYBOARD, PAD_LEFT, true),
        Event::Assign {
            device: KEYBOARD,
            player: 4,
        },
        Event::Modifiers {
            device: PAD,
            modifiers: shift.modifiers,
        },
    ] {
        assert!(router.event(invalid).is_err());
        assert_eq!(router.pending(), pending);
    }
}
