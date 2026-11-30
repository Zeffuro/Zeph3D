use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use evdev::AbsoluteAxisCode as Axis;
use evdev::KeyCode as Key;
use evdev::{AbsInfo, Device};

use super::{GamepadControl, Sample, bit};

const DISCOVERY_INTERVAL: Duration = Duration::from_millis(500);
const MAX_BATCHES_PER_POLL: usize = 8;

#[derive(Default)]
pub(super) struct GamepadReader {
    devices: [Option<Controller>; 4],
    next_discovery: Option<Instant>,
}

impl GamepadReader {
    pub(super) fn samples(&mut self) -> [Option<Sample>; 4] {
        let now = Instant::now();
        if self.devices.iter().any(Option::is_none)
            && self.next_discovery.is_none_or(|next| now >= next)
        {
            self.next_discovery = Some(now + DISCOVERY_INTERVAL);
            self.discover();
        }

        // Discovery precedes sampling so removal gets its own snapshot before slot reuse.
        std::array::from_fn(|id| {
            let slot = &mut self.devices[id];
            match slot.as_mut()?.sample() {
                Ok(sample) => Some(sample),
                Err(_) => {
                    *slot = None;
                    None
                }
            }
        })
    }

    fn discover(&mut self) {
        let Ok(entries) = fs::read_dir("/dev/input") else {
            return;
        };
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                let index = name.to_str()?.strip_prefix("event")?.parse::<u32>().ok()?;
                entry
                    .file_type()
                    .ok()?
                    .is_char_device()
                    .then(|| (index, entry.path()))
            })
            .collect();
        paths.sort_unstable_by_key(|(index, _)| *index);
        for (_, path) in paths {
            let Some(slot) = self.devices.iter().position(Option::is_none) else {
                break;
            };
            if self.devices.iter().flatten().any(|pad| pad.path == path) {
                continue;
            }
            self.devices[slot] = Controller::open(path);
        }
    }
}

struct Controller {
    path: PathBuf,
    device: Device,
    xpad: bool,
    snapshot: Sample,
}

impl Controller {
    fn open(path: PathBuf) -> Option<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .ok()?;
        let device = Device::try_from(file).ok()?;
        // BTN_SOUTH is the kernel's gamepad capability marker (BTN_GAMEPAD).
        if !device.supported_keys()?.contains(Key::BTN_SOUTH) {
            return None;
        }
        let xpad = uses_xpad_driver(&path);
        let snapshot = snapshot(&device, xpad).ok()?;
        Some(Self {
            path,
            device,
            xpad,
            snapshot,
        })
    }

    fn sample(&mut self) -> io::Result<Sample> {
        let mut read_events = false;
        for _ in 0..MAX_BATCHES_PER_POLL {
            match self.device.fetch_events() {
                Ok(events) => {
                    read_events = true;
                    for _ in events {}
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        // A successful fetch can contain only an overflow marker. Read the current
        // kernel state even if that fetch yielded no synchronized events.
        if read_events {
            self.snapshot = snapshot(&self.device, self.xpad)?;
        }
        Ok(self.snapshot)
    }
}

fn uses_xpad_driver(event: &Path) -> bool {
    let Some(name) = event.file_name() else {
        return false;
    };
    let input = Path::new("/sys/class/input").join(name).join("device");
    let Ok(input) = fs::canonicalize(input) else {
        return false;
    };
    input
        .ancestors()
        .take(4)
        .find_map(|path| fs::read_link(path.join("driver")).ok())
        .is_some_and(|driver| driver.file_name().is_some_and(|name| name == "xpad"))
}

fn snapshot(device: &Device, xpad: bool) -> io::Result<Sample> {
    let keys = device.get_key_state()?;
    let mut axes = [None; 64];
    for (code, info) in device.get_absinfo()? {
        axes[usize::from(code.0)] = Some(info);
    }
    Ok(map_sample(
        xpad,
        |key| keys.contains(key),
        |axis| axes[usize::from(axis.0)],
    ))
}

fn map_sample(
    xpad: bool,
    held: impl Fn(Key) -> bool,
    axis: impl Fn(Axis) -> Option<AbsInfo>,
) -> Sample {
    use GamepadControl::*;

    // xpad reports the legacy BTN_X/BTN_Y aliases in reversed physical positions.
    let (west, north) = if xpad {
        (Key::BTN_NORTH, Key::BTN_WEST)
    } else {
        (Key::BTN_WEST, Key::BTN_NORTH)
    };
    let mut buttons = 0;
    for (key, control) in [
        (Key::BTN_SOUTH, ButtonA),
        (Key::BTN_EAST, ButtonB),
        (west, ButtonX),
        (north, ButtonY),
        (Key::BTN_START, Start),
        (Key::BTN_SELECT, Back),
        (Key::BTN_THUMBL, LeftStickClick),
        (Key::BTN_THUMBR, RightStickClick),
        (Key::BTN_TL, LeftBumper),
        (Key::BTN_TR, RightBumper),
        (Key::BTN_DPAD_UP, DpadUp),
        (Key::BTN_DPAD_DOWN, DpadDown),
        (Key::BTN_DPAD_LEFT, DpadLeft),
        (Key::BTN_DPAD_RIGHT, DpadRight),
    ] {
        if held(key) {
            buttons |= bit(control);
        }
    }
    let hat_x = axis(Axis::ABS_HAT0X).map_or(0, |info| info.value());
    let hat_y = axis(Axis::ABS_HAT0Y).map_or(0, |info| info.value());
    let hat_pressure = |code| {
        axis(code)
            .filter(|info| info.minimum() == 0)
            .and_then(trigger_pressure)
    };
    for (pressed, control) in [
        (hat_x < 0, DpadLeft),
        (hat_x > 0, DpadRight),
        (hat_y < 0, DpadUp),
        (hat_y > 0, DpadDown),
        (hat_pressure(Axis::ABS_HAT1Y).unwrap_or(0) > 30, LeftBumper),
        (hat_pressure(Axis::ABS_HAT1X).unwrap_or(0) > 30, RightBumper),
    ] {
        if pressed {
            buttons |= bit(control);
        }
    }
    let stick = |code, invert| axis(code).map_or(0, |info| stick_axis(info, invert));
    let trigger = |hat, common, digital| {
        hat_pressure(hat)
            .or_else(|| axis(common).and_then(trigger_pressure))
            .unwrap_or_else(|| if held(digital) { u8::MAX } else { 0 })
    };
    Sample {
        buttons,
        movement: [stick(Axis::ABS_X, false), stick(Axis::ABS_Y, true)],
        look: [stick(Axis::ABS_RX, false), stick(Axis::ABS_RY, true)],
        triggers: [
            trigger(Axis::ABS_HAT2Y, Axis::ABS_Z, Key::BTN_TL2),
            trigger(Axis::ABS_HAT2X, Axis::ABS_RZ, Key::BTN_TR2),
        ],
    }
}

fn stick_axis(info: AbsInfo, invert: bool) -> i16 {
    let min = i64::from(info.minimum());
    let max = i64::from(info.maximum());
    if min >= max {
        return 0;
    }
    let center = if min < 0 && max > 0 {
        0
    } else {
        (min + max) / 2
    };
    let offset = i64::from(info.value()).clamp(min, max) - center;
    let range = if offset > 0 {
        max - center
    } else if offset < 0 {
        center - min
    } else {
        return 0;
    };
    let offset = if invert { -offset } else { offset };
    let scale = if offset < 0 { 32_768 } else { 32_767 };
    (offset * scale / range) as i16
}

fn trigger_pressure(info: AbsInfo) -> Option<u8> {
    let min = i64::from(info.minimum());
    let max = i64::from(info.maximum());
    (min < max).then(|| {
        let offset = i64::from(info.value()).clamp(min, max) - min;
        (offset * i64::from(u8::MAX) / (max - min)) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use GamepadControl::*;

    fn abs(value: i32, min: i32, max: i32) -> AbsInfo {
        AbsInfo::new(value, min, max, 0, 0, 0)
    }

    #[test]
    fn standard_and_legacy_xpad_face_buttons_follow_physical_positions() {
        for (xpad, key, control) in [
            (false, Key::BTN_WEST, ButtonX),
            (false, Key::BTN_NORTH, ButtonY),
            (true, Key::BTN_NORTH, ButtonX),
            (true, Key::BTN_WEST, ButtonY),
        ] {
            let sample = map_sample(xpad, |held| held == key, |_| None);
            assert_eq!(sample.buttons, bit(control));
        }
    }

    #[test]
    fn normalizes_signed_and_unsigned_sticks_with_inverted_y() {
        let sample = map_sample(
            false,
            |_| false,
            |code| match code {
                Axis::ABS_X => Some(abs(i32::MIN, i32::MIN, i32::MAX)),
                Axis::ABS_Y => Some(abs(255, 0, 255)),
                Axis::ABS_RX => Some(abs(127, 0, 255)),
                Axis::ABS_RY => Some(abs(-128, -128, 127)),
                _ => None,
            },
        );
        assert_eq!(sample.movement, [i16::MIN, i16::MIN]);
        assert_eq!(sample.look, [0, i16::MAX]);
    }

    #[test]
    fn digital_and_hat_dpad_sources_each_keep_a_direction_active() {
        for (digital_down, hat_down) in [(true, true), (true, false), (false, true), (false, false)]
        {
            let sample = map_sample(
                false,
                |key| key == Key::BTN_DPAD_DOWN && digital_down,
                |axis| match axis {
                    Axis::ABS_HAT0X => Some(abs(-1, -1, 1)),
                    Axis::ABS_HAT0Y => Some(abs(i32::from(hat_down), -1, 1)),
                    _ => None,
                },
            );
            assert_eq!(sample.buttons & bit(DpadLeft), bit(DpadLeft));
            assert_eq!(
                sample.buttons & bit(DpadDown) != 0,
                digital_down || hat_down
            );
        }
    }

    #[test]
    fn prefers_valid_analog_triggers_and_falls_back_to_digital() {
        let sample = map_sample(
            false,
            |key| [Key::BTN_TL2, Key::BTN_TR2].contains(&key),
            |axis| match axis {
                Axis::ABS_HAT2Y => Some(abs(256, 0, 1023)),
                Axis::ABS_Z => Some(abs(255, 0, 255)),
                Axis::ABS_RZ => Some(abs(12, 12, 12)),
                _ => None,
            },
        );
        assert_eq!(sample.triggers, [63, 255]);
        let sample = map_sample(
            false,
            |_| false,
            |axis| match axis {
                Axis::ABS_HAT2X => Some(abs(-1, -1, 1)),
                Axis::ABS_RZ => Some(abs(0, -128, 127)),
                _ => None,
            },
        );
        assert_eq!(sample.triggers, [0, 128]);
    }
}
