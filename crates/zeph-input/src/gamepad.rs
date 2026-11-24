use crate::Event;

#[derive(Default)]
pub struct Gamepads {
    #[cfg(windows)]
    slots: [Slot; 4],
}

impl Gamepads {
    #[cfg(windows)]
    pub fn poll(&mut self, mut emit: impl FnMut(Event)) {
        use windows_sys::Win32::UI::Input::XboxController::*;

        for (id, slot) in self.slots.iter_mut().enumerate() {
            let mut state = XINPUT_STATE::default();
            let sample = if unsafe { XInputGetState(id as u32, &mut state) } == 0 {
                let pad = state.Gamepad;
                let mut buttons = 0;
                for (control, flags) in [
                    (GamepadControl::Left, XINPUT_GAMEPAD_DPAD_LEFT),
                    (GamepadControl::Right, XINPUT_GAMEPAD_DPAD_RIGHT),
                    (GamepadControl::Up, XINPUT_GAMEPAD_DPAD_UP),
                    (GamepadControl::Down, XINPUT_GAMEPAD_DPAD_DOWN),
                    (GamepadControl::Reset, XINPUT_GAMEPAD_X),
                    (GamepadControl::Confirm, XINPUT_GAMEPAD_A),
                    (GamepadControl::Jump, XINPUT_GAMEPAD_RIGHT_SHOULDER),
                    (GamepadControl::Interact, XINPUT_GAMEPAD_Y),
                    (GamepadControl::Ability, XINPUT_GAMEPAD_LEFT_SHOULDER),
                    (
                        GamepadControl::Cancel,
                        XINPUT_GAMEPAD_B | XINPUT_GAMEPAD_START,
                    ),
                ] {
                    if pad.wButtons & flags != 0 {
                        buttons |= bit(control);
                    }
                }
                Some(Sample {
                    buttons,
                    movement: [pad.sThumbLX, pad.sThumbLY],
                    look: [pad.sThumbRX, pad.sThumbRY],
                    triggers: [pad.bLeftTrigger, pad.bRightTrigger],
                })
            } else {
                None
            };
            slot.sample(id as u8, sample, &mut emit);
        }
    }

    #[cfg(not(windows))]
    pub fn poll(&mut self, _emit: impl FnMut(Event)) {}

    // The frontend clears its corresponding router devices at the same time.
    pub fn reset(&mut self) {
        #[cfg(windows)]
        for slot in &mut self.slots {
            slot.reset();
        }
    }
}

#[cfg(any(windows, test))]
use crate::{Control, Device, DeviceKind, GamepadControl, Modifiers};

#[cfg(any(windows, test))]
#[derive(Default)]
struct Sample {
    buttons: u16,
    movement: [i16; 2],
    look: [i16; 2],
    triggers: [u8; 2],
}

#[cfg(any(windows, test))]
impl Sample {
    fn axis_buttons(&self, previous: u16) -> u16 {
        use GamepadControl::*;
        let movement = stick(
            self.movement,
            [Left, Right, Up, Down],
            (7849, 6000),
            previous,
        );
        let look = stick(
            self.look,
            [LookLeft, LookRight, LookUp, LookDown],
            (8689, 7000),
            previous,
        );
        let [left, right] = self.triggers.map(i32::from);
        movement
            | look
            | threshold(LeftTrigger, left, (30, 22), previous)
            | threshold(RightTrigger, right, (30, 22), previous)
    }
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Slot {
    connected: bool,
    suppress_next: bool,
    suppressed: u16,
    active: u16,
    axes: u16,
}

#[cfg(any(windows, test))]
impl Slot {
    fn sample(&mut self, id: u8, sample: Option<Sample>, emit: &mut impl FnMut(Event)) {
        let device = Device {
            kind: DeviceKind::Gamepad,
            id,
        };
        let Some(sample) = sample else {
            if self.connected {
                self.connected = false;
                self.active = 0;
                self.axes = 0;
                self.suppressed = 0;
                emit(Event::Disconnect { device });
            }
            return;
        };
        self.connected = true;
        self.axes = sample.axis_buttons(self.axes);
        let held = sample.buttons | self.axes;
        if self.suppress_next {
            self.suppress_next = false;
            self.suppressed = held;
        } else {
            self.suppressed &= held;
        }
        let active = held & !self.suppressed;
        for control in GamepadControl::ALL {
            let bit = bit(control);
            if (active ^ self.active) & bit != 0 {
                emit(Event::Button {
                    device,
                    control: Control::Gamepad(control),
                    pressed: active & bit != 0,
                    modifiers: Modifiers::default(),
                });
            }
        }
        self.active = active;
    }

    fn reset(&mut self) {
        self.active = 0;
        self.suppress_next = true;
    }
}

#[cfg(any(windows, test))]
fn bit(control: GamepadControl) -> u16 {
    1 << control as usize
}

#[cfg(any(windows, test))]
fn stick(
    axes: [i16; 2],
    controls: [GamepadControl; 4],
    thresholds: (i32, i32),
    previous: u16,
) -> u16 {
    let [x, y] = axes.map(i32::from);
    controls
        .into_iter()
        .zip([-x, x, y, -y])
        .fold(0, |held, (control, value)| {
            held | threshold(control, value, thresholds, previous)
        })
}

#[cfg(any(windows, test))]
fn threshold(
    control: GamepadControl,
    value: i32,
    (press, release): (i32, i32),
    previous: u16,
) -> u16 {
    let bit = bit(control);
    let limit = if previous & bit == 0 { press } else { release };
    if value > limit { bit } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_xinput_polls_native_slots() {
        let mut pads = Gamepads::default();
        pads.poll(|event| {
            let Event::Button { device, .. } = event else {
                panic!("unexpected initial XInput event: {event:?}");
            };
            assert_eq!(device.kind, DeviceKind::Gamepad);
            assert!(device.id < 4);
        });
        println!(
            "XInput connected slots: {:?}",
            pads.slots.map(|slot| slot.connected)
        );
    }

    #[test]
    fn rearm_ignores_held_buttons_and_disconnect_is_reported_once() {
        let mut slot = Slot::default();
        let mut events = Vec::new();
        let reset = || Sample {
            buttons: bit(GamepadControl::Reset),
            ..Sample::default()
        };
        slot.sample(2, Some(reset()), &mut |event| events.push(event));
        assert_eq!(events.len(), 1);
        slot.reset();
        slot.sample(2, Some(reset()), &mut |event| events.push(event));
        slot.sample(2, Some(Sample::default()), &mut |event| events.push(event));
        assert_eq!(events.len(), 1);
        slot.sample(2, Some(reset()), &mut |event| events.push(event));
        slot.sample(2, None, &mut |event| events.push(event));
        slot.sample(2, None, &mut |event| events.push(event));
        assert_eq!(events.len(), 3);
        assert_eq!(events[0], events[1]);
        assert_eq!(
            events[2],
            Event::Disconnect {
                device: Device {
                    kind: DeviceKind::Gamepad,
                    id: 2
                }
            }
        );
    }

    #[test]
    fn stick_hysteresis_keeps_diagonals_and_handles_minimum_axis() {
        let left = bit(GamepadControl::Left);
        let up = bit(GamepadControl::Up);
        let movement = |x, y, previous| {
            Sample {
                movement: [x, y],
                ..Sample::default()
            }
            .axis_buttons(previous)
        };
        assert_eq!(movement(i16::MIN, 9000, 0), left | up);
        assert_eq!(movement(-7000, 7000, 0), 0);
        assert_eq!(movement(-7000, 7000, left | up), left | up);
        assert_eq!(movement(-6000, 6000, left | up), 0);
    }

    #[test]
    fn right_stick_and_triggers_are_independent_and_rearm_on_release() {
        use GamepadControl::*;
        let look = bit(LookRight) | bit(LookDown) | bit(LeftTrigger);
        let sample = |x, y, trigger| Sample {
            movement: [-9000, 0],
            look: [x, y],
            triggers: [trigger, 0],
            ..Sample::default()
        };
        assert_eq!(
            sample(i16::MAX, i16::MIN, 64).axis_buttons(0),
            bit(Left) | look
        );
        assert_eq!(sample(8000, -8000, 28).axis_buttons(look), bit(Left) | look);
        assert_eq!(sample(8000, -8000, 28).axis_buttons(0), bit(Left));
        assert_eq!(sample(7000, -7000, 22).axis_buttons(look), bit(Left));

        let mut slot = Slot::default();
        slot.reset();
        let mut events = Vec::new();
        slot.sample(0, Some(sample(10000, 0, 64)), &mut |event| {
            events.push(event)
        });
        assert!(events.is_empty());
        slot.sample(0, Some(Sample::default()), &mut |event| events.push(event));
        slot.sample(0, Some(sample(10000, 0, 64)), &mut |event| {
            events.push(event)
        });
        assert_eq!(events.len(), 3);
    }
}
