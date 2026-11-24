use crate::binding::ResolvedBindings;
use crate::local_duel::{self, KEYBOARD, SECOND_GAMEPAD, SECOND_KEYBOARD};
use crate::{Action, ActionMap, Context, Control, Device, DeviceKind, Event, Key, Modifiers};
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

const PLAYER_COUNT: usize = 4;
const DEVICE_IDS: usize = u8::MAX as usize + 1;
const DEVICES: usize = 3 * DEVICE_IDS;
const ACTIONS: usize = Action::ALL.len();

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ActionSet(u16);

impl ActionSet {
    fn contains(self, action: Action) -> bool {
        self.0 & action.bit() != 0
    }

    fn insert(&mut self, action: Action) {
        self.0 |= action.bit();
    }
}

impl Serialize for ActionSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            Action::ALL
                .into_iter()
                .filter(|action| self.contains(*action)),
        )
    }
}

impl<'de> Deserialize<'de> for ActionSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Actions;
        impl<'de> de::Visitor<'de> for Actions {
            type Value = ActionSet;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a list of distinct action names")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut values: A,
            ) -> Result<ActionSet, A::Error> {
                let mut actions = ActionSet::default();
                while let Some(action) = values.next_element::<Action>()? {
                    if actions.contains(action) {
                        return Err(de::Error::custom("duplicate action in input frame"));
                    }
                    actions.insert(action);
                }
                Ok(actions)
            }
        }
        deserializer.deserialize_seq(Actions)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerActions {
    held: ActionSet,
    pressed: ActionSet,
    released: ActionSet,
}

impl PlayerActions {
    pub fn held(&self, action: Action) -> bool {
        self.held.contains(action)
    }

    pub fn pressed(&self, action: Action) -> bool {
        self.pressed.contains(action)
    }

    pub fn released(&self, action: Action) -> bool {
        self.released.contains(action)
    }

    pub fn movement(&self) -> [f32; 2] {
        [
            self.direction(Action::MoveLeft, Action::MoveRight),
            self.direction(Action::MoveForward, Action::MoveBack),
        ]
    }

    pub fn camera(&self) -> [f32; 3] {
        [
            self.direction(Action::CameraLeft, Action::CameraRight),
            self.direction(Action::CameraUp, Action::CameraDown),
            self.direction(Action::CameraZoomIn, Action::CameraZoomOut),
        ]
    }

    fn direction(&self, negative: Action, positive: Action) -> f32 {
        let intent = |action| f32::from(u8::from(self.held(action) || self.pressed(action)));
        intent(positive) - intent(negative)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InputFrame {
    pub context: Context,
    pub players: [PlayerActions; PLAYER_COUNT],
}

impl InputFrame {
    pub fn without_edges(mut self) -> Self {
        for player in &mut self.players {
            player.pressed = ActionSet::default();
            player.released = ActionSet::default();
        }
        self
    }
}

#[derive(Clone, Copy, Default)]
struct DeviceState {
    down: u64,
    suppressed: u64,
    active: ActionSet,
    pressed: ActionSet,
    released: ActionSet,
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
        self.0.into_iter().enumerate().flat_map(|(word, mut bits)| {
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
}

pub struct Router {
    bindings: ResolvedBindings,
    context: Context,
    local_duel: bool,
    devices: Box<[DeviceState]>,
    devices_with_edges: DevicesWithEdges,
    held_by: [[u16; ACTIONS]; PLAYER_COUNT],
}

impl Router {
    pub fn new(map: &ActionMap) -> Result<Self> {
        Ok(Self {
            bindings: map.resolve()?,
            context: Context::Gameplay,
            local_duel: false,
            devices: vec![DeviceState::default(); DEVICES].into_boxed_slice(),
            devices_with_edges: DevicesWithEdges::default(),
            held_by: [[0; ACTIONS]; PLAYER_COUNT],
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
            let bit = 1 << key as usize;
            // Finish a held key on the same virtual keyboard after a context change.
            if self.devices[device_slot(SECOND_KEYBOARD)].down & bit != 0
                || (self.context == Context::Gameplay
                    && self.devices[device_slot(KEYBOARD)].down & bit == 0)
            {
                return SECOND_KEYBOARD;
            }
        }
        KEYBOARD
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
                let slot = device_slot(device);
                let state = &mut self.devices[slot];
                let bit = 1 << control.index();
                if state.modifiers == modifiers && (state.down & bit != 0) == pressed {
                    return Ok(());
                }
                state.modifiers = modifiers;
                if pressed {
                    state.down |= bit;
                } else {
                    state.down &= !bit;
                    state.suppressed &= !bit;
                }
                self.resolve_device(device, slot);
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
                if self.local_duel {
                    self.devices[slot].released = ActionSet::default();
                }
                self.set_active(slot, ActionSet::default());
                let state = &mut self.devices[slot];
                state.pressed = ActionSet::default();
                state.down = 0;
                state.suppressed = 0;
                state.modifiers = Modifiers::default();
                self.devices_with_edges.set(slot, state.released.0 != 0);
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
        self.devices_with_edges = DevicesWithEdges::default();
    }

    pub fn pending(&self) -> InputFrame {
        let mut frame = InputFrame {
            context: self.context,
            players: std::array::from_fn(|player| {
                let mut actions = PlayerActions::default();
                for action in Action::ALL {
                    if self.held_by[player][action as usize] != 0 {
                        actions.held.insert(action);
                    }
                }
                actions
            }),
        };
        for slot in self.devices_with_edges.iter() {
            let state = &self.devices[slot];
            let player = &mut frame.players[usize::from(state.player)];
            player.pressed.0 |= state.pressed.0;
            player.released.0 |= state.released.0;
        }
        frame
    }

    pub fn next_tick(&mut self) -> InputFrame {
        let frame = self.pending();
        for slot in std::mem::take(&mut self.devices_with_edges).iter() {
            self.devices[slot].pressed = ActionSet::default();
            self.devices[slot].released = ActionSet::default();
        }
        frame
    }

    fn set_context(&mut self, context: Context) {
        if self.context != context {
            self.context = context;
            self.held_by = [[0; ACTIONS]; PLAYER_COUNT];
            self.devices_with_edges = DevicesWithEdges::default();
            for state in self.devices.iter_mut() {
                state.suppressed = state.down;
                state.active = ActionSet::default();
                state.pressed = ActionSet::default();
                state.released = ActionSet::default();
            }
        }
    }

    fn resolve_device(&mut self, device: Device, slot: usize) {
        let state = &self.devices[slot];
        let mut available = state.down & !state.suppressed;
        let mut active = ActionSet::default();
        let offset = Control::offset(device.kind);
        let duel_keyboard = self.local_duel
            && self.context == Context::Gameplay
            && device.kind == DeviceKind::Keyboard;
        while available != 0 {
            let index = available.trailing_zeros() as usize;
            available &= available - 1;
            let authored = self
                .bindings
                .action(self.context, offset + index, state.modifiers);
            let action = if duel_keyboard {
                local_duel::action(device, index, authored)
            } else {
                authored
            };
            if let Some(action) = action {
                active.insert(action);
            }
        }
        self.set_active(slot, active);
    }

    fn set_active(&mut self, slot: usize, active: ActionSet) {
        let state = &mut self.devices[slot];
        let mut changed = state.active.0 ^ active.0;
        state.active = active;
        while changed != 0 {
            let index = changed.trailing_zeros() as usize;
            let bit = 1 << index;
            changed &= changed - 1;
            let count = &mut self.held_by[usize::from(state.player)][index];
            if active.0 & bit != 0 {
                if *count == 0 {
                    state.pressed.0 |= bit;
                }
                *count += 1;
            } else {
                *count -= 1;
                if *count == 0 {
                    state.released.0 |= bit;
                }
            }
        }
        if state.pressed.0 != 0 || state.released.0 != 0 {
            self.devices_with_edges.set(slot, true);
        }
    }

    fn forget_activity(&mut self, slot: usize) {
        self.set_active(slot, ActionSet::default());
        self.devices[slot].pressed = ActionSet::default();
        self.devices[slot].released = ActionSet::default();
        self.devices_with_edges.set(slot, false);
    }
}

fn device_slot(device: Device) -> usize {
    device.kind as usize * DEVICE_IDS + usize::from(device.id)
}

fn check_modifiers(device: Device, modifiers: Modifiers) -> Result<()> {
    ensure!(
        device.kind == DeviceKind::Keyboard || modifiers == Modifiers::default(),
        "only keyboards can report modifiers"
    );
    Ok(())
}
