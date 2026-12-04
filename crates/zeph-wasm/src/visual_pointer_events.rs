use wasmtime::{Caller, Linker, Result};
use zeph_gameplay::runtime_entities::{RuntimeEntity, host, visual_pointer_events::Phase};

use super::{Host, imports::active, runtime_entities::output};

pub(super) const NAMESPACE: &str = "zeph_visual_pointer_events_v1";
const EVENT_BYTES: u32 = 12;

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(NAMESPACE, "event_at", event_at)?;
    Ok(())
}

fn event_at(mut caller: Caller<'_, Host>, index: u32, ptr: u32, capacity: u32) -> Result<u32> {
    active(&caller)?;
    let Some(event) = host::visual_pointer_event(index as usize) else {
        return Ok(0);
    };
    let bytes = output(&mut caller, ptr, capacity, EVENT_BYTES)?;
    let phase: u32 = match event.phase {
        Phase::Entered => 1,
        Phase::Exited => 2,
    };
    let entity = event.entity.map_or(0, RuntimeEntity::opaque);
    bytes[..4].copy_from_slice(&phase.to_le_bytes());
    bytes[4..12].copy_from_slice(&entity.to_le_bytes());
    Ok(1)
}
