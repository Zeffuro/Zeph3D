use super::{ACTIONS, DEVICE_IDS, PLAYER_COUNT, Router, device_slot, set_bits};
use crate::{Device, DeviceKind, GamepadControl, frame::ActionStrengths};

const AXES: usize = GamepadControl::ANALOG.len();
const FULL: u16 = u16::MAX;

type DeviceAxes = [u16; AXES];

pub(super) struct Axes {
    values: Box<[DeviceAxes; DEVICE_IDS]>,
    fractional: [u64; DEVICE_IDS / u64::BITS as usize],
}

impl Default for Axes {
    fn default() -> Self {
        Self {
            values: Box::new([[0; AXES]; DEVICE_IDS]),
            fractional: [0; DEVICE_IDS / u64::BITS as usize],
        }
    }
}

pub(super) fn index(control: GamepadControl) -> Option<usize> {
    GamepadControl::ANALOG
        .iter()
        .position(|&axis| axis == control)
}

impl Axes {
    pub(super) fn set(&mut self, id: u8, axis: usize, magnitude: u16) {
        let id = usize::from(id);
        let values = &mut self.values[id];
        if values[axis] == magnitude {
            return;
        }
        values[axis] = magnitude;
        let word = &mut self.fractional[id / u64::BITS as usize];
        let bit = 1 << (id % u64::BITS as usize);
        if values.iter().any(|&value| is_fractional(value)) {
            *word |= bit;
        } else {
            *word &= !bit;
        }
    }

    pub(super) fn clear_device(&mut self, id: u8) {
        let id = usize::from(id);
        self.values[id] = [0; AXES];
        self.fractional[id / u64::BITS as usize] &= !(1 << (id % u64::BITS as usize));
    }

    pub(super) fn clear(&mut self) {
        self.values.fill([0; AXES]);
        self.fractional.fill(0);
    }

    fn magnitude(&self, id: usize, control: GamepadControl) -> u16 {
        match index(control).map(|axis| self.values[id][axis]) {
            Some(magnitude) if magnitude != 0 => magnitude,
            _ => FULL,
        }
    }
}

fn is_fractional(value: u16) -> bool {
    value != 0 && value != FULL
}

impl Router {
    pub(super) fn action_strengths(&self) -> [ActionStrengths; PLAYER_COUNT] {
        let mut strengths = std::array::from_fn(|_| ActionStrengths::default());
        if self.axes.fractional.iter().all(|&word| word == 0) {
            return strengths;
        }

        let mut counts = [[0u16; ACTIONS]; PLAYER_COUNT];
        let mut maxima = [[0u16; ACTIONS]; PLAYER_COUNT];
        for id in set_bits(self.axes.fractional.into_iter()) {
            let device = Device {
                kind: DeviceKind::Gamepad,
                id: id as u8,
            };
            let state = &self.devices[device_slot(device)];
            if state.active.is_empty() {
                continue;
            }
            let mut device_maxima = [0u16; ACTIONS];
            for control in state.down.without(state.suppressed) {
                if let Some(action) = self.resolve_control(device, control, state.modifiers) {
                    let magnitude = self.axes.magnitude(id, GamepadControl::ALL[control]);
                    device_maxima[action] = device_maxima[action].max(magnitude);
                }
            }
            let player = usize::from(state.player);
            for action in set_bits(state.active.0[..self.action_words].iter().copied()) {
                let magnitude = device_maxima[action];
                if is_fractional(magnitude) {
                    counts[player][action] += 1;
                    maxima[player][action] = maxima[player][action].max(magnitude);
                }
            }
        }
        for (player, strength) in strengths.iter_mut().enumerate() {
            for action in set_bits(self.held[player].0[..self.action_words].iter().copied()) {
                // Any other held device contributes full digital strength.
                if counts[player][action] == self.held_by[player][action] {
                    strength.insert(self.bindings.action(action), maxima[player][action]);
                }
            }
        }
        strengths
    }
}
