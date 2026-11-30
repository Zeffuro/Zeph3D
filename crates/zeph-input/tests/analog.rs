use zeph_input::{
    Action, ActionMap, Context, Control, Device, DeviceKind, Event, GamepadControl, InputFrame,
    Modifiers, Router,
};

const FIRST: Device = Device {
    kind: DeviceKind::Gamepad,
    id: 0,
};
const SECOND: Device = Device {
    kind: DeviceKind::Gamepad,
    id: 255,
};
const AXIS: GamepadControl = GamepadControl::LeftStickRight;

fn axis(device: Device, magnitude: u16) -> Event {
    Event::GamepadAxis {
        device,
        control: AXIS,
        magnitude,
    }
}

fn strength(magnitude: u16) -> f32 {
    f32::from(magnitude) / f32::from(u16::MAX)
}

#[test]
fn fractional_sources_combine_with_other_devices_and_preserve_edges() -> anyhow::Result<()> {
    let mut router = Router::new(&ActionMap::default())?;
    let action = Action::MoveRight;
    router.event(axis(FIRST, 16000))?;
    let frame = router.next_tick();
    let player = &frame.players[0];
    assert!(player.pressed(action) && player.held(action));
    assert_eq!(player.movement(), [strength(16000), 0.0]);
    let encoded = serde_json::to_value(&frame)?;
    assert_eq!(encoded["players"][0]["strengths"][0]["magnitude"], 16000);
    assert_eq!(serde_json::from_value::<InputFrame>(encoded)?, frame);

    router.event(axis(FIRST, 24000))?;
    router.event(axis(SECOND, 48000))?;
    let frame = router.next_tick();
    assert_eq!(frame.players[0].strength(action), strength(48000));
    assert!(!frame.players[0].pressed(action) && !frame.players[0].released(action));
    assert_eq!(frame.clone().without_edges(), frame);

    for pressed in [true, false] {
        router.event(Event::Button {
            device: FIRST,
            control: Control::Gamepad(GamepadControl::DpadRight),
            pressed,
            modifiers: Modifiers::default(),
        })?;
        let frame = router.next_tick();
        assert_eq!(
            frame.players[0].strength(action),
            if pressed { 1.0 } else { strength(48000) }
        );
        assert!(!frame.players[0].pressed(action) && !frame.players[0].released(action));
    }
    router.event(Event::Disconnect { device: SECOND })?;
    assert_eq!(
        router.next_tick().players[0].strength(action),
        strength(24000)
    );
    router.event(axis(FIRST, 0))?;
    let frame = router.next_tick();
    assert_eq!(frame.players[0].strength(action), 0.0);
    assert!(frame.players[0].released(action));
    assert!(
        serde_json::to_value(frame)?["players"][0]
            .get("strengths")
            .is_none()
    );
    Ok(())
}

#[test]
fn axes_rearm_at_neutral_after_context_and_player_changes() -> anyhow::Result<()> {
    let mut router = Router::new(&ActionMap::default())?;
    let action = Action::MoveRight;
    router.event(axis(FIRST, 16384))?;
    router.next_tick();
    router.event(Event::SetContext {
        context: Context::Menu,
    })?;
    router.event(axis(FIRST, 32768))?;
    assert_eq!(router.next_tick().players[0].strength(action), 0.0);
    router.event(axis(FIRST, 0))?;
    router.event(axis(FIRST, 32768))?;
    assert!(router.next_tick().players[0].pressed(action));
    router.event(Event::SetContext {
        context: Context::Gameplay,
    })?;
    router.event(Event::Assign {
        device: FIRST,
        player: 1,
    })?;
    router.event(axis(FIRST, 54000))?;
    assert_eq!(router.next_tick().players[1].strength(action), 0.0);
    router.event(axis(FIRST, 0))?;
    router.event(axis(FIRST, 54000))?;
    assert_eq!(
        router.next_tick().players[1].strength(action),
        strength(54000)
    );
    router.clear_device(FIRST);
    assert_eq!(router.next_tick().players[1].strength(action), 0.0);
    Ok(())
}

#[test]
fn invalid_axis_events_and_normalized_strengths_are_rejected() -> anyhow::Result<()> {
    let mut router = Router::new(&ActionMap::default())?;
    assert!(
        router
            .event(axis(
                Device {
                    kind: DeviceKind::Keyboard,
                    id: 0
                },
                2
            ))
            .is_err()
    );
    assert!(
        router
            .event(Event::GamepadAxis {
                device: FIRST,
                control: GamepadControl::ButtonB,
                magnitude: 2
            })
            .is_err()
    );
    router.event(axis(FIRST, 8192))?;
    let mut data = serde_json::to_value(router.next_tick())?;
    let frame = data["players"][0].as_object_mut().unwrap();
    let mut invalid = frame.clone();
    invalid["held"] = serde_json::json!([]);
    assert!(serde_json::from_value::<zeph_input::PlayerActions>(invalid.into()).is_err());
    let mut invalid = frame.clone();
    let row = invalid["strengths"][0].clone();
    invalid["strengths"].as_array_mut().unwrap().push(row);
    assert!(serde_json::from_value::<zeph_input::PlayerActions>(invalid.into()).is_err());
    frame["strengths"][0]["magnitude"] = serde_json::json!(0);
    assert!(serde_json::from_value::<InputFrame>(data).is_err());
    Ok(())
}
