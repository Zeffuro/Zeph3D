use crate::binding::{MAX_BINDINGS, ResolvedBindings};
use crate::frame::{ActionSet, PLAYER_COUNT};
use crate::local_duel::{self, KEYBOARD, SECOND_GAMEPAD, SECOND_KEYBOARD};
use crate::{
    Action, ActionMap, Context, Control, Device, DeviceKind, Event, InputFrame, Key, Modifiers,
    MouseControl, PlayerActions, TouchControl,
};
use anyhow::{Result, ensure};

mod axes;

const DEVICE_IDS: usize = u8::MAX as usize + 1;
const DEVICES: usize = (DeviceKind::Mouse as usize + 1) * DEVICE_IDS;
const MOUSE: Device = Device {
    kind: DeviceKind::Mouse,
    id: 0,
};
const TOUCH: Device = Device {
    kind: DeviceKind::Touch,
    id: 0,
};
const ACTIONS: usize = Action::ALL.len() + MAX_BINDINGS;
const WORDS: usize = ACTIONS.div_ceil(u64::BITS as usize);
const CONTROL_WORDS: usize = Key::COUNT.div_ceil(u64::BITS as usize);

#[derive(Clone, Copy, Default)]
struct Buttons([u64; CONTROL_WORDS]);

impl Buttons {
    fn contains(self, index: usize) -> bool {
        self.0[index / 64] & (1 << (index % 64)) != 0
    }

    fn set(&mut self, index: usize, down: bool) {
        let word = &mut self.0[index / 64];
        let bit = 1 << (index % 64);
        if down {
            *word |= bit;
        } else {
            *word &= !bit;
        }
    }

    fn without(self, suppressed: Self) -> impl Iterator<Item = usize> {
        set_bits(
            self.0
                .into_iter()
                .zip(suppressed.0)
                .map(|(down, blocked)| down & !blocked),
        )
    }
}

#[derive(Clone, Copy, Default)]
struct Slots([u64; WORDS]);

impl Slots {
    fn set(&mut self, index: usize, active: bool) {
        let word = &mut self.0[index / 64];
        let mask = 1 << (index % 64);
        if active {
            *word |= mask;
        } else {
            *word &= !mask;
        }
    }

    fn is_empty(self) -> bool {
        self.0 == [0; WORDS]
    }

    fn merge(&mut self, other: &Self, words: usize) {
        for (word, other) in self.0[..words].iter_mut().zip(&other.0) {
            *word |= other;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct DeviceState {
    down: Buttons,
    suppressed: Buttons,
    active: Slots,
    pressed: Slots,
    released: Slots,
    modifiers: Modifiers,
    player: u8,
}

#[derive(Clone, Copy, Default)]
struct DevicesWithEdges([u64; DEVICES / u64::BITS as usize]);

impl DevicesWithEdges {
    fn set(&mut self, device: usize, dirty: bool) {
        let word = &mut self.0[device / u64::BITS as usize];
        let bit = 1 << (device % u64::BITS as usize);
        if dirty {
            *word |= bit;
        } else {
            *word &= !bit;
        }
    }

    fn iter(self) -> impl Iterator<Item = usize> {
        set_bits(self.0.into_iter())
    }
}

pub struct Router {
    bindings: ResolvedBindings,
    action_words: usize,
    named: bool,
    context: Context,
    local_duel: bool,
    devices: Box<[DeviceState]>,
    devices_with_edges: DevicesWithEdges,
    held_by: [[u16; ACTIONS]; PLAYER_COUNT],
    held: [Slots; PLAYER_COUNT],
    axes: axes::Axes,
}

impl Router {
    pub fn new(map: &ActionMap) -> Result<Self> {
        let bindings = map.resolve()?;
        let action_count = bindings.action_count();
        Ok(Self {
            bindings,
            action_words: action_count.div_ceil(u64::BITS as usize),
            named: action_count > Action::ALL.len(),
            context: Context::Gameplay,
            local_duel: false,
            devices: vec![DeviceState::default(); DEVICES].into_boxed_slice(),
            devices_with_edges: DevicesWithEdges::default(),
            held_by: [[0; ACTIONS]; PLAYER_COUNT],
            held: [Slots::default(); PLAYER_COUNT],
            axes: axes::Axes::default(),
        })
    }

    pub fn for_local_duel(map: &ActionMap) -> Result<Self> {
        let mut router = Self::new(map)?;
        router.local_duel = true;
        router.devices[device_slot(SECOND_KEYBOARD)].player = 1;
        router.devices[device_slot(SECOND_GAMEPAD)].player = 1;
        Ok(router)
    }

    pub fn keyboard_device(&self, key: Key) -> Device {
        if self.local_duel && local_duel::second_key(key) {
            let index = key as usize;
            // Finish a held key on the same virtual keyboard after a context change.
            if self.devices[device_slot(SECOND_KEYBOARD)]
                .down
                .contains(index)
                || (self.context == Context::Gameplay
                    && !self.devices[device_slot(KEYBOARD)].down.contains(index))
            {
                return SECOND_KEYBOARD;
            }
        }
        KEYBOARD
    }

    pub fn has_named_keyboard_binding(&self, key: Key, modifiers: Modifiers) -> bool {
        matches!(
            self.keyboard_binding(key, modifiers),
            Some(Action::Named(_))
        )
    }

    pub fn keyboard_binding(&self, key: Key, modifiers: Modifiers) -> Option<Action> {
        let index = key as usize;
        self.resolve_control(self.keyboard_device(key), index, modifiers)
            .map(|slot| self.bindings.action(slot))
    }

    pub fn keyboard_button(&mut self, key: Key, pressed: bool, modifiers: Modifiers) -> Result<()> {
        let device = self.keyboard_device(key);
        self.event(Event::Button {
            device,
            control: Control::Keyboard(key),
            pressed,
            modifiers,
        })?;
        if self.local_duel {
            self.event(Event::Modifiers {
                device: if device == KEYBOARD {
                    SECOND_KEYBOARD
                } else {
                    KEYBOARD
                },
                modifiers,
            })?;
        }
        Ok(())
    }

    pub fn keyboard_modifiers(&mut self, modifiers: Modifiers) -> Result<()> {
        self.event(Event::Modifiers {
            device: KEYBOARD,
            modifiers,
        })?;
        if self.local_duel {
            self.event(Event::Modifiers {
                device: SECOND_KEYBOARD,
                modifiers,
            })?;
        }
        Ok(())
    }

    pub fn clear_keyboards(&mut self) {
        self.clear_device(KEYBOARD);
        if self.local_duel {
            self.clear_device(SECOND_KEYBOARD);
        }
    }

    pub fn has_mouse_binding(&self, control: MouseControl, modifiers: Modifiers) -> bool {
        self.resolve_control(MOUSE, control as usize, modifiers)
            .is_some()
    }

    pub fn mouse_button(
        &mut self,
        control: MouseControl,
        pressed: bool,
        modifiers: Modifiers,
    ) -> Result<()> {
        self.event(Event::Button {
            device: MOUSE,
            control: Control::Mouse(control),
            pressed,
            modifiers,
        })
    }

    pub fn mouse_wheel(&mut self, control: MouseControl, modifiers: Modifiers) -> Result<()> {
        ensure!(control.is_wheel(), "expected a mouse wheel direction");
        self.mouse_button(control, true, modifiers)?;
        self.mouse_button(control, false, modifiers)
    }

    pub fn mouse_modifiers(&mut self, modifiers: Modifiers) -> Result<()> {
        self.event(Event::Modifiers {
            device: MOUSE,
            modifiers,
        })
    }

    pub fn clear_mouse(&mut self) {
        self.clear_device(MOUSE);
    }

    pub fn has_touch_binding(&self, control: TouchControl) -> bool {
        self.resolve_control(TOUCH, control as usize, Modifiers::default())
            .is_some()
    }

    pub fn touch_tap(&mut self) -> Result<()> {
        self.touch_pulse(TouchControl::Tap).map(|_| ())
    }

    pub fn touch_pulse(&mut self, control: TouchControl) -> Result<bool> {
        if !self.has_touch_binding(control) {
            return Ok(false);
        }
        for pressed in [true, false] {
            self.event(Event::Button {
                device: TOUCH,
                control: Control::Touch(control),
                pressed,
                modifiers: Modifiers::default(),
            })?;
        }
        Ok(true)
    }

    pub fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Button {
                device,
                control,
                pressed,
                modifiers,
            } => {
                ensure!(
                    control.kind() == device.kind,
                    "input control does not match device"
                );
                check_modifiers(device, modifiers)?;
                if let Control::Gamepad(control) = control
                    && let Some(axis) = axes::index(control)
                {
                    self.axes.set(device.id, axis, 0);
                }
                self.set_button(device, control.index(), pressed, modifiers);
            }
            Event::GamepadAxis {
                device,
                control,
                magnitude,
            } => {
                ensure!(
                    device.kind == DeviceKind::Gamepad,
                    "axis input requires a gamepad device"
                );
                let axis = axes::index(control).ok_or_else(|| {
                    anyhow::anyhow!("expected a gamepad stick direction or trigger")
                })?;
                self.axes.set(device.id, axis, magnitude);
                self.set_button(
                    device,
                    control as usize,
                    magnitude != 0,
                    Modifiers::default(),
                );
            }
            Event::Modifiers { device, modifiers } => {
                check_modifiers(device, modifiers)?;
                let slot = device_slot(device);
                if self.devices[slot].modifiers != modifiers {
                    self.devices[slot].modifiers = modifiers;
                    self.resolve_device(device, slot);
                }
            }
            Event::Disconnect { device } => {
                let slot = device_slot(device);
                if device.kind == DeviceKind::Gamepad {
                    self.axes.clear_device(device.id);
                }
                if self.local_duel {
                    self.devices[slot].released = Slots::default();
                }
                self.set_active(slot, Slots::default());
                let state = &mut self.devices[slot];
                state.pressed = Slots::default();
                state.down = Buttons::default();
                state.suppressed = Buttons::default();
                state.modifiers = Modifiers::default();
                self.devices_with_edges
                    .set(slot, !state.released.is_empty());
            }
            Event::Assign { device, player } => {
                ensure!(
                    usize::from(player) < PLAYER_COUNT,
                    "input player must be in 0..{PLAYER_COUNT}"
                );
                let slot = device_slot(device);
                if self.devices[slot].player != player {
                    self.forget_activity(slot);
                    let state = &mut self.devices[slot];
                    state.player = player;
                    state.suppressed = state.down;
                }
            }
            Event::SetContext { context } => self.set_context(context),
        }
        Ok(())
    }

    pub fn clear_device(&mut self, device: Device) {
        let slot = device_slot(device);
        self.forget_activity(slot);
        if device.kind == DeviceKind::Gamepad {
            self.axes.clear_device(device.id);
        }
        self.devices[slot] = DeviceState {
            player: self.devices[slot].player,
            ..DeviceState::default()
        };
    }

    pub fn clear(&mut self) {
        for state in self.devices.iter_mut() {
            *state = DeviceState {
                player: state.player,
                ..DeviceState::default()
            };
        }
        self.held_by = [[0; ACTIONS]; PLAYER_COUNT];
        self.held = [Slots::default(); PLAYER_COUNT];
        self.devices_with_edges = DevicesWithEdges::default();
        self.axes.clear();
    }

    pub fn pending(&self) -> InputFrame {
        let mut pressed = [Slots::default(); PLAYER_COUNT];
        let mut released = [Slots::default(); PLAYER_COUNT];
        for slot in self.devices_with_edges.iter() {
            let state = &self.devices[slot];
            let player = usize::from(state.player);
            pressed[player].merge(&state.pressed, self.action_words);
            released[player].merge(&state.released, self.action_words);
        }
        let mut strengths = self.action_strengths();
        InputFrame {
            context: self.context,
            players: std::array::from_fn(|player| PlayerActions {
                held: self.action_set(&self.held[player]),
                pressed: self.action_set(&pressed[player]),
                released: self.action_set(&released[player]),
                strengths: std::mem::take(&mut strengths[player]),
            }),
        }
    }

    fn action_set(&self, slots: &Slots) -> ActionSet {
        let builtin = slots.0[0] as u16;
        let mut set = ActionSet::from_builtin(builtin);
        if self.named {
            let words = std::iter::once(slots.0[0] & !u64::from(u16::MAX))
                .chain(slots.0[1..self.action_words].iter().copied());
            for index in set_bits(words) {
                set.insert(self.bindings.action(index));
            }
        }
        set
    }

    pub fn next_tick(&mut self) -> InputFrame {
        let frame = self.pending();
        for slot in std::mem::take(&mut self.devices_with_edges).iter() {
            self.devices[slot].pressed = Slots::default();
            self.devices[slot].released = Slots::default();
        }
        frame
    }

    fn set_context(&mut self, context: Context) {
        if self.context != context {
            self.context = context;
            self.held_by = [[0; ACTIONS]; PLAYER_COUNT];
            self.held = [Slots::default(); PLAYER_COUNT];
            self.devices_with_edges = DevicesWithEdges::default();
            for state in self.devices.iter_mut() {
                state.suppressed = state.down;
                state.active = Slots::default();
                state.pressed = Slots::default();
                state.released = Slots::default();
            }
        }
    }

    fn resolve_device(&mut self, device: Device, slot: usize) {
        let state = &self.devices[slot];
        let mut active = Slots::default();
        for index in state.down.without(state.suppressed) {
            if let Some(action) = self.resolve_control(device, index, state.modifiers) {
                active.set(action, true);
            }
        }
        self.set_active(slot, active);
    }

    fn set_button(&mut self, device: Device, index: usize, pressed: bool, modifiers: Modifiers) {
        let slot = device_slot(device);
        let state = &mut self.devices[slot];
        if state.modifiers == modifiers && state.down.contains(index) == pressed {
            return;
        }
        state.modifiers = modifiers;
        state.down.set(index, pressed);
        if !pressed {
            state.suppressed.set(index, false);
        }
        self.resolve_device(device, slot);
    }

    fn resolve_control(&self, device: Device, index: usize, modifiers: Modifiers) -> Option<usize> {
        let offset = Control::offset(device.kind);
        let authored = self
            .bindings
            .resolve_control(self.context, offset + index, modifiers);
        if self.local_duel
            && self.context == Context::Gameplay
            && device.kind == DeviceKind::Keyboard
        {
            let builtin = authored.and_then(|slot| Action::ALL.get(slot)).copied();
            local_duel::action(device, index, builtin)
                .and_then(Action::builtin_index)
                .or(authored
                    .filter(|&slot| slot >= Action::ALL.len() && !local_duel::reserves_key(index)))
        } else {
            authored
        }
    }

    fn set_active(&mut self, slot: usize, active: Slots) {
        let state = &mut self.devices[slot];
        let player = usize::from(state.player);
        let mut dirty = false;
        for word in 0..self.action_words {
            let next = active.0[word];
            let mut changed = state.active.0[word] ^ next;
            state.active.0[word] = next;
            while changed != 0 {
                let index = changed.trailing_zeros() as usize;
                let bit = 1 << index;
                changed &= changed - 1;
                let count = &mut self.held_by[player][word * u64::BITS as usize + index];
                if next & bit != 0 {
                    if *count == 0 {
                        state.pressed.0[word] |= bit;
                        self.held[player].0[word] |= bit;
                        dirty = true;
                    }
                    *count += 1;
                } else {
                    *count -= 1;
                    if *count == 0 {
                        state.released.0[word] |= bit;
                        self.held[player].0[word] &= !bit;
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            self.devices_with_edges.set(slot, true);
        }
    }

    fn forget_activity(&mut self, slot: usize) {
        self.set_active(slot, Slots::default());
        self.devices[slot].pressed = Slots::default();
        self.devices[slot].released = Slots::default();
        self.devices_with_edges.set(slot, false);
    }
}

fn set_bits(words: impl Iterator<Item = u64>) -> impl Iterator<Item = usize> {
    words.enumerate().flat_map(|(word, mut bits)| {
        std::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let bit = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(word * u64::BITS as usize + bit)
        })
    })
}

fn device_slot(device: Device) -> usize {
    device.kind as usize * DEVICE_IDS + usize::from(device.id)
}

fn check_modifiers(device: Device, modifiers: Modifiers) -> Result<()> {
    ensure!(
        device.kind.supports_modifiers() || modifiers == Modifiers::default(),
        "only keyboards and mice can report modifiers"
    );
    Ok(())
}
