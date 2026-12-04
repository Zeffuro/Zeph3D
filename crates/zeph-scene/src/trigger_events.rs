use zeph_gameplay::runtime_entities::TriggerPhase;

use crate::{EntityId, Runtime};

pub struct SceneTriggerEvent<'a> {
    pub trigger: &'a str,
    pub phase: TriggerPhase,
    pub trigger_entity: Option<EntityId>,
    pub actor: Option<EntityId>,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
#[derive(Default)]
pub(crate) struct TriggerEvents {
    pub(crate) enabled: bool,
    tick: Option<u64>,
    pending: EventBuffer,
    active: EventBuffer,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
#[derive(Default)]
struct EventBuffer {
    rows: Vec<PendingTriggerEvent>,
    len: usize,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) struct PendingTriggerEvent {
    pub trigger: String,
    pub phase: TriggerPhase,
    pub trigger_entity: Option<EntityId>,
    pub actor: Option<EntityId>,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl EventBuffer {
    fn push(&mut self, event: SceneTriggerEvent<'_>) {
        if let Some(row) = self.rows.get_mut(self.len) {
            row.trigger.clear();
            row.trigger.push_str(event.trigger);
            row.phase = event.phase;
            row.trigger_entity = event.trigger_entity;
            row.actor = event.actor;
        } else {
            self.rows.push(PendingTriggerEvent {
                trigger: event.trigger.into(),
                phase: event.phase,
                trigger_entity: event.trigger_entity,
                actor: event.actor,
            });
        }
        self.len += 1;
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl TriggerEvents {
    pub(crate) fn at_tick(&mut self, tick: u64) -> Option<&[PendingTriggerEvent]> {
        if !self.enabled {
            return None;
        }
        if self.tick != Some(tick) {
            self.tick = Some(tick);
            std::mem::swap(&mut self.active, &mut self.pending);
            self.pending.len = 0;
        }
        Some(&self.active.rows[..self.active.len])
    }
}

impl Runtime {
    pub fn enable_script_trigger_events(&mut self) {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        {
            #[cfg(feature = "luau")]
            let luau = self.has_luau_scripts();
            #[cfg(not(feature = "luau"))]
            let luau = false;
            #[cfg(feature = "wasm")]
            let wasm = self.has_wasm_trigger_reader();
            #[cfg(not(feature = "wasm"))]
            let wasm = false;
            if let Some(mut state) = self.resources.get_mut::<crate::script_state::ScriptState>() {
                state.trigger_events.enabled = luau || wasm;
            }
            if luau || wasm {
                self.property_topology.enable();
            }
        }
    }

    pub fn script_trigger_events_enabled(&self) -> bool {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        return self
            .resources
            .get::<crate::script_state::ScriptState>()
            .is_some_and(|state| state.trigger_events.enabled);
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        false
    }

    pub fn publish_runtime_trigger_events<'a>(
        &mut self,
        events: impl IntoIterator<Item = SceneTriggerEvent<'a>>,
    ) {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if let Some(mut state) = self.resources.get_mut::<crate::script_state::ScriptState>()
            && state.trigger_events.enabled
        {
            for event in events {
                state.trigger_events.pending.push(event);
            }
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let _ = events;
    }
}
