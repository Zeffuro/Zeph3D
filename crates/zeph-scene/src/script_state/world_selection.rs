use crate::{EntityId, Runtime};

#[cfg(any(feature = "luau", feature = "wasm"))]
use super::ScriptState;

#[cfg(all(test, any(feature = "luau", feature = "wasm")))]
mod tests;

#[cfg(any(feature = "luau", feature = "wasm"))]
#[derive(Clone, Copy, Default)]
pub(crate) struct WorldSelectionIds {
    pub(crate) focused: Option<EntityId>,
    pub(crate) activated: Option<EntityId>,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
#[derive(Default)]
pub(crate) struct WorldSelectionState {
    next: WorldSelectionIds,
    sampled_tick: Option<u64>,
    current: WorldSelectionIds,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl WorldSelectionState {
    pub(crate) fn at_tick(&mut self, tick: u64) -> WorldSelectionIds {
        if self.sampled_tick != Some(tick) {
            self.sampled_tick = Some(tick);
            self.current = self.next;
            self.next.activated = None;
        }
        self.current
    }
}

impl Runtime {
    /// Make the fixed-tick selection snapshot available to scene scripts.
    pub fn enable_world_selection(&mut self) {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        {
            self.ensure_script_state();
            self.resources
                .get_mut::<ScriptState>()
                .expect("script state")
                .world_selection
                .get_or_insert_with(Default::default);
            self.property_topology.enable();
        }
    }

    /// Stage focus and an optional activation for the next fixed tick.
    pub fn set_world_selection(&mut self, focused: Option<EntityId>, activated: Option<EntityId>) {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if let Some(mut state) = self.resources.get_mut::<ScriptState>()
            && let Some(selection) = &mut state.world_selection
        {
            selection.next = WorldSelectionIds { focused, activated };
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let _ = (focused, activated);
    }
}
