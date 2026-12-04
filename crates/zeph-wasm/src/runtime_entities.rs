use wasmtime::{Caller, Linker, Result, ensure, format_err};
use zeph_gameplay::runtime_entities::{RayError, RayHit3d, RayQuery3d, RuntimeEntity, host};

use super::{
    Host,
    imports::{active, exported_memory, range},
};

mod properties;
pub(super) use properties::is_component_import;

pub(super) const NAMESPACE: &str = "zeph_runtime_entities_v1";
const HIT_BYTES: u32 = 40;
const VECTOR_BYTES: u32 = 12;
const INCLUDE_SENSORS: u32 = 1;
const EXCLUDE_SELF: u32 = 2;

pub(super) fn link(linker: &mut Linker<Host>, uses_component_fields: bool) -> Result<()> {
    linker.func_wrap(NAMESPACE, "cast_ray_3d", cast_ray_3d)?;
    linker.func_wrap(NAMESPACE, "translation", translation)?;
    linker.func_wrap(NAMESPACE, "set_outline_enabled", set_outline_enabled)?;
    properties::link(linker, uses_component_fields)
}

#[allow(clippy::too_many_arguments)]
fn cast_ray_3d(
    mut caller: Caller<'_, Host>,
    ox: f32,
    oy: f32,
    oz: f32,
    dx: f32,
    dy: f32,
    dz: f32,
    distance: f32,
    mask: u32,
    flags: u32,
    output_ptr: u32,
    output_len: u32,
) -> Result<i32> {
    active(&caller)?;
    let output = output(&mut caller, output_ptr, output_len, HIT_BYTES)?;
    if flags & !(INCLUDE_SENSORS | EXCLUDE_SELF) != 0 {
        return Ok(-2);
    }
    match host::cast_ray_3d(RayQuery3d {
        origin: [ox, oy, oz],
        direction: [dx, dy, dz],
        distance,
        mask,
        include_sensors: flags & INCLUDE_SENSORS != 0,
        exclude_self: flags & EXCLUDE_SELF != 0,
    }) {
        Ok(Some(hit)) => {
            write_hit(output, hit);
            Ok(1)
        }
        Ok(None) => Ok(0),
        Err(RayError::Unavailable) => Ok(-1),
        Err(RayError::InvalidQuery) => Ok(-2),
    }
}

fn translation(
    mut caller: Caller<'_, Host>,
    token: u64,
    output_ptr: u32,
    output_len: u32,
) -> Result<u32> {
    active(&caller)?;
    let output = output(&mut caller, output_ptr, output_len, VECTOR_BYTES)?;
    let Some(value) = RuntimeEntity::from_opaque(token).and_then(host::translation) else {
        return Ok(0);
    };
    write_vector(output, value);
    Ok(1)
}

fn set_outline_enabled(caller: Caller<'_, Host>, token: u64, enabled: u32) -> Result<u32> {
    active(&caller)?;
    if enabled > 1 {
        return Ok(0);
    }
    Ok(u32::from(RuntimeEntity::from_opaque(token).is_some_and(
        |entity| host::set_outline_enabled(entity, enabled == 1),
    )))
}

pub(super) fn output<'a>(
    caller: &'a mut Caller<'_, Host>,
    pointer: u32,
    length: u32,
    required: u32,
) -> Result<&'a mut [u8]> {
    ensure!(
        length >= required,
        "Wasm runtime entity output is too small"
    );
    let memory = exported_memory(caller)
        .ok_or_else(|| format_err!("Wasm runtime entity queries need exported memory"))?;
    memory
        .data_mut(caller)
        .get_mut(range(pointer, required))
        .ok_or_else(|| format_err!("Wasm runtime entity output is out of bounds"))
}

fn write_hit(output: &mut [u8], hit: RayHit3d) {
    output[..4].copy_from_slice(&1_u32.to_le_bytes());
    let token = hit.entity.map_or(0, RuntimeEntity::opaque);
    output[4..12].copy_from_slice(&token.to_le_bytes());
    write_vector(&mut output[12..24], hit.position);
    write_vector(&mut output[24..36], hit.normal);
    output[36..40].copy_from_slice(&hit.distance.to_le_bytes());
}

fn write_vector(output: &mut [u8], vector: [f32; 3]) {
    let (words, _) = output.as_chunks_mut::<4>();
    for (bytes, value) in words.iter_mut().zip(vector) {
        *bytes = value.to_le_bytes();
    }
}
