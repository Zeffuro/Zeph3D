use wasmtime::{Caller, Linker, Result, format_err};
use zeph_gameplay::runtime_entities::{RuntimeEntity, SpawnError, host};

use super::{
    Host,
    imports::{active, exported_memory, range},
    runtime_entities::output,
};

pub(super) const NAMESPACE: &str = "zeph_prefab_spawn_v1";

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(NAMESPACE, "spawn", spawn)?;
    linker.func_wrap(NAMESPACE, "despawn", despawn)?;
    Ok(())
}

fn spawn(
    mut caller: Caller<'_, Host>,
    id: u32,
    len: u32,
    x: f32,
    y: f32,
    z: f32,
    token: u32,
) -> Result<i32> {
    active(&caller)?;
    output(&mut caller, token, 8, 8)?;
    if !(1..=64).contains(&len) {
        return Ok(-2);
    }
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm prefab spawning needs exported memory"))?;
    let bytes = memory
        .data(&caller)
        .get(range(id, len))
        .ok_or_else(|| format_err!("Wasm prefab ID is outside guest memory"))?;
    let Ok(key) = std::str::from_utf8(bytes) else {
        return Ok(-2);
    };
    let result = host::spawn_prefab(key, [x, y, z]);
    Ok(match result {
        Ok(entity) => {
            output(&mut caller, token, 8, 8)?.copy_from_slice(&entity.opaque().to_le_bytes());
            1
        }
        Err(SpawnError::Unavailable) => -1,
        Err(SpawnError::UnknownPrefab) => -2,
        Err(SpawnError::InvalidPosition) => -3,
        Err(SpawnError::Capacity) => -4,
    })
}

fn despawn(caller: Caller<'_, Host>, token: u64) -> Result<u32> {
    active(&caller)?;
    Ok(u32::from(
        RuntimeEntity::from_opaque(token).is_some_and(host::despawn_prefab),
    ))
}
