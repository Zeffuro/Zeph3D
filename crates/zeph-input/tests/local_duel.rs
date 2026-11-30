use zeph_input::{
    Action, ActionMap, Binding, Context, Control, Device, DeviceKind, Event, GamepadControl,
    InputFrame, Key, Modifiers, Router,
};

const KEYBOARD: Device = Device {
    kind: DeviceKind::Keyboard,
    id: 0,
};
const SECOND_KEYBOARD: Device = Device { id: 1, ..KEYBOARD };
const PAD: Device = Device {
    kind: DeviceKind::Gamepad,
    id: 0,
};
const SECOND_PAD: Device = Device { id: 1, ..PAD };
const PLAIN: Modifiers = Modifiers {
    shift: false,
    control: false,
    alt: false,
    logo: false,
};

fn button(device: Device, control: Control, pressed: bool) -> Event {
    Event::Button {
        device,
        control,
        pressed,
        modifiers: PLAIN,
    }
}

#[test]
fn shared_duel_keyboard_routes_taps_to_distinct_seats() -> anyhow::Result<()> {
    let map = ActionMap::default();
    let mut router = Router::for_local_duel(&map)?;
    for (device, player, key, action) in [
        (KEYBOARD, 0, Key::A, Action::MoveLeft),
        (KEYBOARD, 0, Key::D, Action::MoveRight),
        (KEYBOARD, 0, Key::F, Action::Ability),
        (KEYBOARD, 0, Key::R, Action::Reset),
        (SECOND_KEYBOARD, 1, Key::J, Action::MoveLeft),
        (SECOND_KEYBOARD, 1, Key::L, Action::MoveRight),
        (SECOND_KEYBOARD, 1, Key::K, Action::Ability),
    ] {
        let wrong_device = Device {
            id: 1 - device.id,
            ..device
        };
        assert_eq!(router.keyboard_device(key), device);
        for pressed in [true, false] {
            router.event(button(wrong_device, Control::Keyboard(key), pressed))?;
        }
        assert_eq!(router.next_tick(), InputFrame::default());
        for pressed in [true, false] {
            router.keyboard_button(key, pressed, PLAIN)?;
        }
        let frame = router.next_tick();
        assert!(frame.players[player].pressed(action));
        assert!(frame.players[player].released(action));
        assert!(!frame.players[player].held(action));
        assert_eq!(frame.players[1 - player], Default::default());
    }
    router.keyboard_button(Key::D, true, PLAIN)?;
    router.keyboard_button(Key::K, true, PLAIN)?;
    let frame = router.next_tick();
    assert!(frame.players[0].held(Action::MoveRight));
    assert!(frame.players[1].pressed(Action::Ability));
    router.clear_keyboards();
    assert_eq!(router.next_tick(), InputFrame::default());
    assert!(map.is_default());
    Ok(())
}

#[test]
fn local_duel_discarded_controller_edges_do_not_affect_the_other_seat() -> anyhow::Result<()> {
    let mut router = Router::for_local_duel(&ActionMap::default())?;
    let left = Control::Gamepad(GamepadControl::Left);
    let strike = Control::Gamepad(GamepadControl::Ability);
    router.event(button(PAD, left, true))?;
    router.event(button(SECOND_PAD, left, true))?;
    let moving = router.next_tick();
    assert!(moving.players[0].held(Action::MoveLeft));
    assert!(moving.players[1].held(Action::MoveLeft));
    for pressed in [true, false] {
        router.event(button(SECOND_PAD, strike, pressed))?;
    }
    assert!(router.pending().players[1].pressed(Action::Ability));
    assert!(router.pending().players[1].released(Action::Ability));
    router.event(Event::Disconnect { device: SECOND_PAD })?;
    let unplugged = router.next_tick();
    assert!(unplugged.players[0].held(Action::MoveLeft));
    assert!(!unplugged.players[0].released(Action::MoveLeft));
    assert!(!unplugged.players[1].held(Action::MoveLeft));
    assert!(unplugged.players[1].released(Action::MoveLeft));
    assert!(!unplugged.players[1].pressed(Action::Ability));
    assert!(!unplugged.players[1].released(Action::Ability));
    assert_eq!(router.next_tick().players[1], Default::default());
    router.event(button(SECOND_PAD, strike, true))?;
    assert!(router.next_tick().players[1].pressed(Action::Ability));
    Ok(())
}

#[test]
fn duel_keyboard_releases_on_the_original_seat_when_switching_context() -> anyhow::Result<()> {
    let shift = Modifiers {
        shift: true,
        ..PLAIN
    };
    let mut map = ActionMap::default();
    map.bindings.extend([
        Binding {
            action: Action::Confirm,
            context: Context::Menu,
            control: Control::Keyboard(Key::J),
            modifiers: shift,
        },
        Binding {
            action: Action::MoveLeft,
            context: Context::Menu,
            control: Control::Keyboard(Key::J),
            modifiers: PLAIN,
        },
    ]);
    let mut router = Router::for_local_duel(&map)?;
    router.keyboard_button(Key::A, true, PLAIN)?;
    router.keyboard_button(Key::J, true, PLAIN)?;
    router.keyboard_button(Key::Escape, true, PLAIN)?;
    let frame = router.pending();
    assert!(frame.players[0].pressed(Action::Cancel));
    assert!(frame.players[0].held(Action::MoveLeft));
    assert!(frame.players[1].held(Action::MoveLeft));

    router.event(Event::SetContext {
        context: Context::Menu,
    })?;
    router.keyboard_button(Key::J, true, shift)?;
    assert_eq!(router.next_tick().players, InputFrame::default().players);
    router.keyboard_button(Key::J, false, PLAIN)?;
    assert_eq!(router.keyboard_device(Key::J), KEYBOARD);
    router.keyboard_button(Key::J, true, PLAIN)?;
    let frame = router.next_tick();
    assert!(frame.players[0].pressed(Action::MoveLeft));
    assert_eq!(frame.players[1], Default::default());
    router.keyboard_modifiers(shift)?;
    let frame = router.next_tick();
    assert!(frame.players[0].released(Action::MoveLeft));
    assert!(frame.players[0].pressed(Action::Confirm));

    router.event(Event::SetContext {
        context: Context::Gameplay,
    })?;
    router.keyboard_button(Key::J, true, shift)?;
    assert_eq!(router.next_tick(), InputFrame::default());
    router.keyboard_button(Key::J, false, shift)?;
    assert_eq!(router.keyboard_device(Key::J), SECOND_KEYBOARD);
    router.keyboard_button(Key::J, true, shift)?;
    let frame = router.next_tick();
    assert_eq!(frame.players[0], Default::default());
    assert!(frame.players[1].pressed(Action::MoveLeft));
    Ok(())
}

#[test]
fn duel_overlay_respects_authored_binding_limits_and_explicit_assignment() -> anyhow::Result<()> {
    let mut map = ActionMap {
        bindings: Vec::new(),
        named_actions: Vec::new(),
    };
    for key in [
        Key::A,
        Key::B,
        Key::C,
        Key::D,
        Key::E,
        Key::F,
        Key::G,
        Key::H,
        Key::I,
        Key::J,
        Key::K,
        Key::L,
        Key::M,
        Key::N,
        Key::O,
        Key::P,
    ] {
        for chord in 0..16 {
            map.bindings.push(Binding {
                action: Action::MoveForward,
                context: Context::Gameplay,
                control: Control::Keyboard(key),
                modifiers: Modifiers {
                    shift: chord & 1 != 0,
                    control: chord & 2 != 0,
                    alt: chord & 4 != 0,
                    logo: chord & 8 != 0,
                },
            });
        }
    }
    let mut ordinary = Router::new(&map)?;
    let mut duel = Router::for_local_duel(&map)?;
    ordinary.keyboard_button(Key::K, true, PLAIN)?;
    assert!(ordinary.next_tick().players[0].pressed(Action::MoveForward));
    duel.event(Event::Assign {
        device: SECOND_KEYBOARD,
        player: 3,
    })?;
    duel.keyboard_button(Key::K, true, PLAIN)?;
    let frame = duel.next_tick();
    assert!(frame.players[3].pressed(Action::Ability));
    assert_eq!(frame.players[1], Default::default());
    duel.clear_keyboards();
    duel.keyboard_button(Key::K, true, PLAIN)?;
    assert!(duel.next_tick().players[3].pressed(Action::Ability));
    duel.keyboard_button(Key::B, true, PLAIN)?;
    assert_eq!(duel.next_tick().players[0], Default::default());

    map.bindings.push(map.bindings[0]);
    assert!(Router::for_local_duel(&map).is_err());
    Ok(())
}
