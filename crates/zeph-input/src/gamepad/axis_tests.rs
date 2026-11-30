use super::*;
use GamepadControl::*;

fn axis(id: u8, control: GamepadControl, magnitude: u16) -> Event {
    Event::GamepadAxis {
        device: gamepad(id),
        control,
        magnitude,
    }
}

fn poll_one(pads: &mut Gamepads, mut sample: Sample) -> Vec<Event> {
    let mut events = Vec::new();
    pads.poll_samples(
        true,
        |event| events.push(event),
        |id| (id == 0).then(|| std::mem::take(&mut sample)),
    );
    events
}

#[test]
fn axis_samples_report_changes_and_release_at_hysteresis_boundary() {
    let mut pads = Gamepads::default();
    let sample = |pads: &mut Gamepads, x, trigger| {
        poll_one(
            pads,
            Sample {
                movement: [x, 0],
                triggers: [0, trigger],
                ..Sample::default()
            },
        )
    };
    assert!(sample(&mut pads, 7849, 30).is_empty());
    let first = sample(&mut pads, 10_000, 60);
    assert_eq!(
        first,
        [axis(0, RightTrigger, 8738), axis(0, LeftStickRight, 5657)]
    );
    let stronger = sample(&mut pads, 20_000, 120);
    assert_eq!(
        stronger,
        [axis(0, RightTrigger, 26214), axis(0, LeftStickRight, 31957)]
    );
    assert!(sample(&mut pads, 20_000, 120).is_empty());
    assert_eq!(
        sample(&mut pads, 6001, 23),
        [axis(0, RightTrigger, 1), axis(0, LeftStickRight, 1)]
    );
    assert_eq!(
        sample(&mut pads, 6000, 22),
        [axis(0, RightTrigger, 0), axis(0, LeftStickRight, 0)]
    );
    assert!(sample(&mut pads, 0, 0).is_empty());
}

#[test]
fn reset_suppresses_held_axis_updates_until_rearmed() {
    let mut pads = Gamepads::default();
    let sample = |pads: &mut Gamepads, look| {
        poll_one(
            pads,
            Sample {
                look: [0, look],
                ..Sample::default()
            },
        )
    };
    assert_eq!(sample(&mut pads, i16::MIN), [axis(0, LookDown, u16::MAX)]);
    pads.reset();
    assert!(sample(&mut pads, -7500).is_empty());
    assert!(sample(&mut pads, -25_000).is_empty());
    assert!(sample(&mut pads, 0).is_empty());
    assert_eq!(sample(&mut pads, i16::MIN), [axis(0, LookDown, u16::MAX)]);
    assert_eq!(
        sample(&mut pads, i16::MAX),
        [axis(0, LookUp, u16::MAX), axis(0, LookDown, 0)]
    );
}

#[test]
fn pressed_controls_precede_axis_release_and_disconnect_across_slots() {
    let mut pads = Gamepads::default();
    let mut events = Vec::new();
    assert_eq!(
        poll_one(
            &mut pads,
            Sample {
                movement: [i16::MIN, 0],
                ..Sample::default()
            },
        ),
        [axis(0, LeftStickLeft, u16::MAX)]
    );
    pads.poll_samples(
        true,
        |event| events.push(event),
        |id| {
            (id == 3).then_some(Sample {
                buttons: bit(ButtonA),
                triggers: [u8::MAX, 0],
                ..Sample::default()
            })
        },
    );
    assert_eq!(
        events,
        [
            axis(3, LeftTrigger, u16::MAX),
            Event::Button {
                device: gamepad(3),
                control: Control::Gamepad(ButtonA),
                pressed: true,
                modifiers: Modifiers::default(),
            },
            axis(0, LeftStickLeft, 0),
            Event::Disconnect { device: gamepad(0) },
        ]
    );
}
