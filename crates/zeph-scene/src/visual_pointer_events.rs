use crate::{EntityId, Runtime};

#[cfg(all(test, any(feature = "luau", feature = "wasm")))]
mod tests;

#[cfg(any(feature = "luau", feature = "wasm"))]
mod fixed {
    use zeph_gameplay::runtime_entities::visual_pointer_events::Phase;

    use crate::EntityId;

    #[derive(Clone, Copy, Default)]
    pub(crate) struct PointerChanges {
        exited: Option<EntityId>,
        entered: Option<EntityId>,
    }

    impl PointerChanges {
        pub(crate) fn at(self, index: usize) -> Option<(Phase, EntityId)> {
            match (index, self.exited, self.entered) {
                (0, Some(entity), _) => Some((Phase::Exited, entity)),
                (0, None, Some(entity)) | (1, Some(_), Some(entity)) => {
                    Some((Phase::Entered, entity))
                }
                _ => None,
            }
        }
    }

    #[derive(Default)]
    pub(crate) struct PointerEvents {
        sampled: Option<EntityId>,
        previous: Option<EntityId>,
        tick: Option<u64>,
        changes: PointerChanges,
    }

    impl PointerEvents {
        pub(crate) fn sample(&mut self, sampled: Option<EntityId>) {
            self.sampled = sampled;
        }

        pub(crate) fn at_tick(&mut self, tick: u64) -> PointerChanges {
            if self.tick != Some(tick) {
                self.tick = Some(tick);
                self.changes = if self.sampled != self.previous {
                    PointerChanges {
                        exited: self.previous,
                        entered: self.sampled,
                    }
                } else {
                    PointerChanges::default()
                };
                self.previous = self.sampled;
            }
            self.changes
        }
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use fixed::{PointerChanges, PointerEvents};

impl Runtime {
    pub fn is_visible_visual(&self, entity: EntityId) -> bool {
        self.resources
            .get::<crate::Extraction>()
            .is_some_and(|extraction| {
                extraction.indices.get(&entity).is_some_and(|&index| {
                    let node = &extraction.nodes[index];
                    node.visible && node.visual.is_some()
                })
            })
    }

    pub fn enable_visual_pointer_events(&mut self) -> bool {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        {
            #[cfg(feature = "luau")]
            let luau = self.has_luau_scripts();
            #[cfg(not(feature = "luau"))]
            let luau = false;
            #[cfg(feature = "wasm")]
            let wasm = self.has_wasm_visual_pointer_reader();
            #[cfg(not(feature = "wasm"))]
            let wasm = false;
            if (luau || wasm)
                && let Some(mut state) =
                    self.resources.get_mut::<crate::script_state::ScriptState>()
            {
                state
                    .visual_pointer_events
                    .get_or_insert_with(Default::default);
                self.property_topology.enable();
                return true;
            }
        }
        false
    }

    pub fn set_visual_pointer_target(&mut self, target: Option<EntityId>) {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if let Some(mut state) = self.resources.get_mut::<crate::script_state::ScriptState>()
            && let Some(events) = &mut state.visual_pointer_events
        {
            events.sample(target);
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let _ = target;
    }

    #[cfg(not(any(feature = "luau", feature = "wasm")))]
    pub fn spawned_visual_pointer_address(&self, _entity: EntityId) -> Option<(u64, u32)> {
        None
    }

    #[cfg(not(any(feature = "luau", feature = "wasm")))]
    pub fn spawned_visual_pointer_entity(&self, _instance: u64, _member: u32) -> Option<EntityId> {
        None
    }
}
