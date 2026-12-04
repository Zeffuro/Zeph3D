use wasmtime::{Caller, Linker, Result, format_err};
use zeph_gameplay::runtime_entities::{RuntimeEntity, TriggerPhase, host};

use super::{Host, imports::active, runtime_entities::output};

pub(super) const NAMESPACE: &str = "zeph_trigger_events_v1";
const EVENT_BYTES: u32 = 20;

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(NAMESPACE, "event_at", event_at)?;
    linker.func_wrap(NAMESPACE, "read_trigger_id", read_trigger_id)?;
    Ok(())
}

fn event_at(mut caller: Caller<'_, Host>, index: u32, ptr: u32, capacity: u32) -> Result<u32> {
    active(&caller)?;
    let Some(event) = host::trigger_event(index as usize) else {
        return Ok(0);
    };
    let bytes = output(&mut caller, ptr, capacity, EVENT_BYTES)?;
    let phase: u32 = match event.phase {
        TriggerPhase::Entered => 1,
        TriggerPhase::Exited => 2,
        TriggerPhase::Interacted => 3,
    };
    let trigger = event.trigger_entity.map_or(0, RuntimeEntity::opaque);
    let actor = event.actor.map_or(0, RuntimeEntity::opaque);
    bytes[..4].copy_from_slice(&phase.to_le_bytes());
    bytes[4..12].copy_from_slice(&trigger.to_le_bytes());
    bytes[12..20].copy_from_slice(&actor.to_le_bytes());
    Ok(1)
}

fn read_trigger_id(
    mut caller: Caller<'_, Host>,
    index: u32,
    ptr: u32,
    capacity: u32,
) -> Result<i32> {
    active(&caller)?;
    host::with_trigger_id(index as usize, |id| {
        let Some(id) = id else {
            return Ok(-1);
        };
        let len =
            i32::try_from(id.len()).map_err(|_| format_err!("Wasm trigger ID is too long"))?;
        if len > 0 && capacity >= len as u32 {
            output(&mut caller, ptr, capacity, len as u32)?.copy_from_slice(id.as_bytes());
        }
        Ok(len)
    })
}
