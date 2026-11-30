use crate::Event;

#[cfg(target_os = "linux")]
mod linux;

#[derive(Default)]
pub struct Gamepads {
    #[cfg(any(windows, target_os = "linux", test))]
    slots: [Slot; 4],
    #[cfg(target_os = "linux")]
    linux: linux::GamepadReader,
}

impl Gamepads {
    pub fn poll(&mut self, emit: impl FnMut(Event)) {
        self.poll_native(false, emit);
    }

    pub fn poll_with_axes(&mut self, emit: impl FnMut(Event)) {
        self.poll_native(true, emit);
    }

    #[cfg(windows)]
    fn poll_native(&mut self, with_axes: bool, emit: impl FnMut(Event)) {
        self.poll_samples(with_axes, emit, Sample::read_xinput);
    }

    #[cfg(target_os = "linux")]
    fn poll_native(&mut self, with_axes: bool, emit: impl FnMut(Event)) {
        let mut samples = self.linux.samples();
        self.poll_samples(with_axes, emit, |id| samples[usize::from(id)].take());
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn poll_native(&mut self, _with_axes: bool, _emit: impl FnMut(Event)) {}

    // The frontend clears its corresponding router devices at the same time.
    pub fn reset(&mut self) {
        #[cfg(any(windows, target_os = "linux", test))]
        for slot in &mut self.slots {
            slot.reset();
        }
    }

    #[cfg(any(windows, target_os = "linux", test))]
    fn poll_samples(
        &mut self,
        with_axes: bool,
        mut emit: impl FnMut(Event),
        mut read: impl FnMut(u8) -> Option<Sample>,
    ) {
        let changes: [_; 4] =
            std::array::from_fn(|id| self.slots[id].sample(read(id as u8), with_axes));
        // Preserve a shared action when it moves between physical sources in one poll.
        for (id, change) in changes.iter().enumerate() {
            emit_changes(
                &mut emit,
                gamepad(id as u8),
                change.pressed,
                change.axis_changed,
                Some(&self.slots[id].magnitudes),
            );
        }
        for (id, change) in changes.into_iter().enumerate() {
            let device = gamepad(id as u8);
            emit_changes(
                &mut emit,
                device,
                change.released,
                change.axis_released,
                None,
            );
            if change.disconnected {
                emit(Event::Disconnect { device });
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux", test))]
use crate::{Control, Device, DeviceKind, GamepadControl, Modifiers};

#[cfg(any(windows, target_os = "linux", test))]
#[derive(Clone, Copy, Default)]
struct Sample {
    buttons: u64,
    movement: [i16; 2],
    look: [i16; 2],
    triggers: [u8; 2],
}

#[cfg(any(windows, target_os = "linux", test))]
impl Sample {
    #[cfg(windows)]
    fn read_xinput(id: u8) -> Option<Self> {
        use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};

        let mut state = XINPUT_STATE::default();
        (unsafe { XInputGetState(u32::from(id), &mut state) } == 0)
            .then(|| Self::from_xinput(state.Gamepad))
    }

    #[cfg(windows)]
    fn from_xinput(pad: windows_sys::Win32::UI::Input::XboxController::XINPUT_GAMEPAD) -> Self {
        use windows_sys::Win32::UI::Input::XboxController::*;

        use GamepadControl::*;
        let mut buttons = 0;
        for (control, flag) in [
            (DpadUp, XINPUT_GAMEPAD_DPAD_UP),
            (DpadDown, XINPUT_GAMEPAD_DPAD_DOWN),
            (DpadLeft, XINPUT_GAMEPAD_DPAD_LEFT),
            (DpadRight, XINPUT_GAMEPAD_DPAD_RIGHT),
            (Start, XINPUT_GAMEPAD_START),
            (Back, XINPUT_GAMEPAD_BACK),
            (LeftStickClick, XINPUT_GAMEPAD_LEFT_THUMB),
            (RightStickClick, XINPUT_GAMEPAD_RIGHT_THUMB),
            (LeftBumper, XINPUT_GAMEPAD_LEFT_SHOULDER),
            (RightBumper, XINPUT_GAMEPAD_RIGHT_SHOULDER),
            (ButtonA, XINPUT_GAMEPAD_A),
            (ButtonB, XINPUT_GAMEPAD_B),
            (ButtonX, XINPUT_GAMEPAD_X),
            (ButtonY, XINPUT_GAMEPAD_Y),
        ] {
            if pad.wButtons & flag != 0 {
                buttons |= bit(control);
            }
        }
        Self {
            buttons,
            movement: [pad.sThumbLX, pad.sThumbLY],
            look: [pad.sThumbRX, pad.sThumbRY],
            triggers: [pad.bLeftTrigger, pad.bRightTrigger],
        }
    }

    fn raw_axes(&self) -> impl Iterator<Item = RawAxis> {
        use GamepadControl::*;
        let movement = stick(
            self.movement,
            [LeftStickLeft, LeftStickRight, LeftStickUp, LeftStickDown],
            (7849, 6000),
        );
        let look = stick(
            self.look,
            [LookLeft, LookRight, LookUp, LookDown],
            (8689, 7000),
        );
        let triggers = [LeftTrigger, RightTrigger]
            .into_iter()
            .zip(self.triggers)
            .map(|(control, value)| RawAxis {
                control,
                value: i32::from(value),
                press: 30,
                release: 22,
                max: i32::from(u8::MAX),
            });
        movement.chain(look).chain(triggers)
    }

    fn axis_buttons(&self, previous: u64) -> u64 {
        self.raw_axes()
            .filter(|axis| axis.held(previous))
            .fold(0, |held, axis| held | bit(axis.control))
    }
}

#[cfg(any(windows, target_os = "linux", test))]
struct Slot {
    connected: bool,
    suppress_next: bool,
    suppressed: u64,
    active: u64,
    axes: u64,
    magnitudes: [u16; GamepadControl::COUNT],
}

#[cfg(any(windows, target_os = "linux", test))]
impl Default for Slot {
    fn default() -> Self {
        Self {
            connected: false,
            suppress_next: false,
            suppressed: 0,
            active: 0,
            axes: 0,
            magnitudes: [0; GamepadControl::COUNT],
        }
    }
}

#[cfg(any(windows, target_os = "linux", test))]
#[derive(Default)]
struct Changes {
    pressed: u64,
    released: u64,
    axis_changed: u64,
    axis_released: u64,
    disconnected: bool,
}

#[cfg(any(windows, target_os = "linux", test))]
impl Slot {
    fn sample(&mut self, sample: Option<Sample>, with_axes: bool) -> Changes {
        let Some(sample) = sample else {
            let disconnected = std::mem::take(&mut self.connected);
            let axis_released = if with_axes {
                self.active & self.axes
            } else {
                0
            };
            if disconnected {
                self.active = 0;
                self.axes = 0;
                self.suppressed = 0;
                self.magnitudes.fill(0);
            }
            return Changes {
                axis_released,
                disconnected,
                ..Changes::default()
            };
        };
        self.connected = true;
        let previous_axes = self.axes;
        self.axes = sample.axis_buttons(self.axes);
        let held = sample.buttons | self.axes;
        if self.suppress_next {
            self.suppress_next = false;
            self.suppressed = held;
        } else {
            self.suppressed &= held;
        }
        let active = held & !self.suppressed;
        let previous = std::mem::replace(&mut self.active, active);
        let mut changes = Changes {
            pressed: active & !previous,
            released: previous & !active,
            ..Changes::default()
        };
        if with_axes {
            changes.pressed &= !self.axes;
            changes.axis_released = changes.released & previous_axes;
            changes.released &= !previous_axes;
            for axis in sample.raw_axes() {
                let axis_bit = bit(axis.control);
                let magnitude = if active & axis_bit != 0 {
                    axis.magnitude()
                } else {
                    0
                };
                let previous =
                    std::mem::replace(&mut self.magnitudes[axis.control as usize], magnitude);
                if magnitude != 0 && magnitude != previous {
                    changes.axis_changed |= axis_bit;
                }
            }
        } else {
            self.magnitudes.fill(0);
        }
        changes
    }

    fn reset(&mut self) {
        self.active = 0;
        self.magnitudes.fill(0);
        self.suppress_next = true;
    }
}

#[cfg(any(windows, target_os = "linux", test))]
fn gamepad(id: u8) -> Device {
    Device {
        kind: DeviceKind::Gamepad,
        id,
    }
}

#[cfg(any(windows, target_os = "linux", test))]
fn emit_changes(
    emit: &mut impl FnMut(Event),
    device: Device,
    buttons: u64,
    axes: u64,
    magnitudes: Option<&[u16; GamepadControl::COUNT]>,
) {
    let mut controls = buttons | axes;
    while controls != 0 {
        let index = controls.trailing_zeros() as usize;
        controls &= controls - 1;
        let control = GamepadControl::ALL[index];
        if axes & bit(control) != 0 {
            emit(Event::GamepadAxis {
                device,
                control,
                magnitude: magnitudes.map_or(0, |values| values[index]),
            });
        } else {
            emit(Event::Button {
                device,
                control: Control::Gamepad(control),
                pressed: magnitudes.is_some(),
                modifiers: Modifiers::default(),
            });
        }
    }
}

#[cfg(any(windows, target_os = "linux", test))]
fn bit(control: GamepadControl) -> u64 {
    1 << control as usize
}

#[cfg(any(windows, target_os = "linux", test))]
fn stick(
    axes: [i16; 2],
    controls: [GamepadControl; 4],
    (press, release): (i32, i32),
) -> impl Iterator<Item = RawAxis> {
    let [x, y] = axes.map(i32::from);
    controls
        .into_iter()
        .zip([-x, x, y, -y])
        .map(move |(control, value)| RawAxis {
            control,
            value,
            press,
            release,
            max: i32::from(i16::MAX),
        })
}

#[cfg(any(windows, target_os = "linux", test))]
struct RawAxis {
    control: GamepadControl,
    value: i32,
    press: i32,
    release: i32,
    max: i32,
}

#[cfg(any(windows, target_os = "linux", test))]
impl RawAxis {
    fn held(&self, previous: u64) -> bool {
        let limit = if previous & bit(self.control) == 0 {
            self.press
        } else {
            self.release
        };
        self.value > limit
    }

    fn magnitude(&self) -> u16 {
        let offset = (self.value.min(self.max) - self.press).max(0);
        let magnitude = offset * i32::from(u16::MAX) / (self.max - self.press);
        magnitude.max(1) as u16
    }
}

#[cfg(test)]
mod axis_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use GamepadControl::*;

    fn button(id: u8, control: GamepadControl, pressed: bool) -> Event {
        Event::Button {
            device: gamepad(id),
            control: Control::Gamepad(control),
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    fn poll_one(pads: &mut Gamepads, id: u8, mut sample: Option<Sample>, events: &mut Vec<Event>) {
        pads.poll_samples(
            false,
            |event| events.push(event),
            |slot| {
                if slot == id { sample.take() } else { None }
            },
        );
    }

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

        let mut pads = Gamepads::default();
        pads.poll_with_axes(|event| {
            let device = match event {
                Event::GamepadAxis {
                    device, magnitude, ..
                } => {
                    assert!(magnitude > 0);
                    device
                }
                Event::Button { device, .. } => device,
                _ => panic!("unexpected initial XInput event: {event:?}"),
            };
            assert_eq!(device.kind, DeviceKind::Gamepad);
            assert!(device.id < 4);
        });
    }

    #[cfg(windows)]
    #[test]
    fn xinput_standard_buttons_emit_their_physical_controls() {
        use windows_sys::Win32::UI::Input::XboxController::*;

        for (flag, control) in [
            (XINPUT_GAMEPAD_A, ButtonA),
            (XINPUT_GAMEPAD_B, ButtonB),
            (XINPUT_GAMEPAD_X, ButtonX),
            (XINPUT_GAMEPAD_Y, ButtonY),
            (XINPUT_GAMEPAD_START, Start),
            (XINPUT_GAMEPAD_BACK, Back),
            (XINPUT_GAMEPAD_LEFT_THUMB, LeftStickClick),
            (XINPUT_GAMEPAD_RIGHT_THUMB, RightStickClick),
            (XINPUT_GAMEPAD_LEFT_SHOULDER, LeftBumper),
            (XINPUT_GAMEPAD_RIGHT_SHOULDER, RightBumper),
            (XINPUT_GAMEPAD_DPAD_LEFT, DpadLeft),
            (XINPUT_GAMEPAD_DPAD_RIGHT, DpadRight),
            (XINPUT_GAMEPAD_DPAD_UP, DpadUp),
            (XINPUT_GAMEPAD_DPAD_DOWN, DpadDown),
        ] {
            let mut pads = Gamepads::default();
            let mut events = Vec::new();
            let raw = XINPUT_GAMEPAD {
                wButtons: flag,
                ..Default::default()
            };
            poll_one(&mut pads, 0, Some(Sample::from_xinput(raw)), &mut events);
            poll_one(&mut pads, 0, Some(Sample::default()), &mut events);
            assert_eq!(
                events,
                [button(0, control, true), button(0, control, false)]
            );
        }
    }

    #[test]
    fn rearm_ignores_held_buttons_and_disconnect_is_reported_once() {
        let mut pads = Gamepads::default();
        let mut events = Vec::new();
        let reset = || Sample {
            buttons: bit(ButtonX) | bit(Back),
            ..Sample::default()
        };
        poll_one(&mut pads, 2, Some(reset()), &mut events);
        assert_eq!(events, [button(2, ButtonX, true), button(2, Back, true)]);
        events.clear();
        pads.reset();
        poll_one(&mut pads, 2, Some(reset()), &mut events);
        poll_one(
            &mut pads,
            2,
            Some(Sample {
                buttons: bit(Back),
                ..Sample::default()
            }),
            &mut events,
        );
        assert!(events.is_empty());
        poll_one(&mut pads, 2, Some(reset()), &mut events);
        poll_one(&mut pads, 2, None, &mut events);
        poll_one(&mut pads, 2, None, &mut events);
        assert_eq!(
            events,
            [
                button(2, ButtonX, true),
                Event::Disconnect { device: gamepad(2) }
            ]
        );
    }

    #[test]
    fn stick_hysteresis_keeps_diagonals_and_handles_minimum_axis() {
        let left = bit(LeftStickLeft);
        let up = bit(LeftStickUp);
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
        let look = bit(LookRight) | bit(LookDown) | bit(LeftTrigger);
        let sample = |x, y, trigger| Sample {
            movement: [-9000, 0],
            look: [x, y],
            triggers: [trigger, 0],
            ..Sample::default()
        };
        assert_eq!(
            sample(i16::MAX, i16::MIN, 64).axis_buttons(0),
            bit(LeftStickLeft) | look
        );
        assert_eq!(
            sample(8000, -8000, 28).axis_buttons(look),
            bit(LeftStickLeft) | look
        );
        assert_eq!(sample(8000, -8000, 28).axis_buttons(0), bit(LeftStickLeft));
        assert_eq!(
            sample(7000, -7000, 22).axis_buttons(look),
            bit(LeftStickLeft)
        );

        let mut pads = Gamepads::default();
        pads.reset();
        let mut events = Vec::new();
        poll_one(&mut pads, 0, Some(sample(10000, 0, 64)), &mut events);
        assert!(events.is_empty());
        poll_one(&mut pads, 0, Some(Sample::default()), &mut events);
        poll_one(&mut pads, 0, Some(sample(10000, 0, 64)), &mut events);
        assert_eq!(
            events,
            [
                button(0, LookRight, true),
                button(0, LeftTrigger, true),
                button(0, LeftStickLeft, true)
            ]
        );
    }

    #[test]
    fn physical_presses_precede_releases_and_disconnects_across_slots() {
        let mut pads = Gamepads::default();
        let mut events = Vec::new();
        pads.poll_samples(
            false,
            |event| events.push(event),
            |id| match id {
                0 => Some(Sample {
                    buttons: bit(DpadLeft),
                    ..Sample::default()
                }),
                1 => Some(Sample {
                    buttons: bit(ButtonB),
                    ..Sample::default()
                }),
                _ => None,
            },
        );
        assert_eq!(
            events,
            [button(0, DpadLeft, true), button(1, ButtonB, true)]
        );
        events.clear();
        pads.poll_samples(
            false,
            |event| events.push(event),
            |id| match id {
                0 => Some(Sample {
                    movement: [-9000, 0],
                    ..Sample::default()
                }),
                2 => Some(Sample {
                    buttons: bit(Start),
                    ..Sample::default()
                }),
                _ => None,
            },
        );
        assert_eq!(
            events,
            [
                button(0, LeftStickLeft, true),
                button(2, Start, true),
                button(0, DpadLeft, false),
                Event::Disconnect { device: gamepad(1) },
            ]
        );
    }
}
