use crate::{Action, Device, DeviceKind, Key};

pub(super) const KEYBOARD: Device = Device {
    kind: DeviceKind::Keyboard,
    id: 0,
};
pub(super) const SECOND_KEYBOARD: Device = Device {
    kind: DeviceKind::Keyboard,
    id: 1,
};
pub(super) const SECOND_GAMEPAD: Device = Device {
    kind: DeviceKind::Gamepad,
    id: 1,
};

const KEYS: [Option<(Device, Action)>; Key::COUNT] = {
    let mut keys = [None; Key::COUNT];
    keys[Key::A as usize] = Some((KEYBOARD, Action::MoveLeft));
    keys[Key::D as usize] = Some((KEYBOARD, Action::MoveRight));
    keys[Key::F as usize] = Some((KEYBOARD, Action::Ability));
    keys[Key::R as usize] = Some((KEYBOARD, Action::Reset));
    keys[Key::J as usize] = Some((SECOND_KEYBOARD, Action::MoveLeft));
    keys[Key::L as usize] = Some((SECOND_KEYBOARD, Action::MoveRight));
    keys[Key::K as usize] = Some((SECOND_KEYBOARD, Action::Ability));
    keys
};

pub(super) fn second_key(key: Key) -> bool {
    KEYS[key as usize].is_some_and(|(device, _)| device == SECOND_KEYBOARD)
}

pub(super) fn reserves_key(index: usize) -> bool {
    KEYS[index].is_some()
}

pub(super) fn action(device: Device, index: usize, authored: Option<Action>) -> Option<Action> {
    match KEYS[index] {
        Some((keyboard, action)) => (device == keyboard).then_some(action),
        None => authored.filter(|action| *action == Action::Cancel),
    }
}
