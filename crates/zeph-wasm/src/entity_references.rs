use wasmtime::{Caller, Linker, Result, format_err};
use zeph_gameplay::properties::PropertyKey;

use super::{
    Host,
    entity_properties::{MAX_ID_BYTES, decode_value, encode_value, write_output},
    imports::{active, exported_memory, range},
};

pub(super) const NAMESPACE: &str = "zeph_entity_refs_v1";
pub(super) const MAX_COMPONENT_IDENTIFIER_BYTES: u32 = 96;

pub(super) fn is_native_import(name: &str) -> bool {
    matches!(
        name,
        "resolve_native" | "read_native" | "read_native_text" | "write_native"
    )
}

pub(super) fn link(linker: &mut Linker<Host>, uses_native: bool) -> Result<()> {
    linker.func_wrap(NAMESPACE, "resolve", resolve)?;
    linker.func_wrap(NAMESPACE, "read", read)?;
    linker.func_wrap(NAMESPACE, "write", write)?;
    if uses_native {
        linker.func_wrap(NAMESPACE, "resolve_native", resolve_native)?;
        linker.func_wrap(NAMESPACE, "read_native", read_native)?;
        linker.func_wrap(NAMESPACE, "read_native_text", read_native_text)?;
        linker.func_wrap(NAMESPACE, "write_native", write_native)?;
    }
    Ok(())
}

fn resolve(mut caller: Caller<'_, Host>, field_ptr: u32, field_len: u32) -> Result<u32> {
    active(&caller)?;
    if !(1..=MAX_ID_BYTES).contains(&field_len) {
        return Ok(0);
    }
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm entity reference needs exported memory"))?;
    let bytes = memory
        .data(&caller)
        .get(range(field_ptr, field_len))
        .ok_or_else(|| format_err!("Wasm entity reference field is out of bounds"))?;
    let field = std::str::from_utf8(bytes)
        .map_err(|_| format_err!("Wasm entity reference field is not UTF-8"))?;
    Ok(caller
        .data()
        .entity_references
        .as_ref()
        .and_then(|frame| frame.slot(field))
        .and_then(|slot| u32::try_from(slot).ok())
        .and_then(|slot| slot.checked_add(1))
        .unwrap_or(0))
}

fn read(mut caller: Caller<'_, Host>, handle: u32, key: u32, output: u32) -> Result<u32> {
    let host = active(&caller)?;
    let Some((slot, key)) = address(handle, key) else {
        return Ok(0);
    };
    let Some(value) = host
        .entity_references
        .as_ref()
        .and_then(|frame| frame.get(slot, key))
    else {
        return Ok(0);
    };
    let (tag, words) = encode_value(value);
    write_output(&mut caller, output, words)?;
    Ok(tag)
}

fn write(
    mut caller: Caller<'_, Host>,
    handle: u32,
    key: u32,
    tag: u32,
    x: u32,
    y: u32,
    z: u32,
) -> Result<u32> {
    active(&caller)?;
    let Some((slot, key)) = address(handle, key) else {
        return Ok(0);
    };
    let Some(value) = decode_value(tag, [x, y, z]) else {
        return Ok(0);
    };
    Ok(u32::from(
        caller
            .data_mut()
            .entity_references
            .as_mut()
            .is_some_and(|frame| frame.set(slot, key, value).is_ok()),
    ))
}

fn address(handle: u32, key: u32) -> Option<(usize, PropertyKey)> {
    Some((
        handle.checked_sub(1)? as usize,
        PropertyKey::from_wire(key)?,
    ))
}

fn resolve_native(
    mut caller: Caller<'_, Host>,
    handle: u32,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
) -> Result<u32> {
    let host = active(&caller)?;
    let Some(slot) = handle.checked_sub(1).map(|slot| slot as usize) else {
        return Ok(0);
    };
    if !host
        .entity_references
        .as_ref()
        .is_some_and(|frame| slot < frame.target_ids().len())
        || !(1..=MAX_COMPONENT_IDENTIFIER_BYTES).contains(&component_len)
        || !(1..=MAX_COMPONENT_IDENTIFIER_BYTES).contains(&field_len)
    {
        return Ok(0);
    }

    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm component field needs exported memory"))?;
    let data = memory.data(&caller);
    let identifier = |ptr, len| {
        let bytes = data
            .get(range(ptr, len))
            .ok_or_else(|| format_err!("Wasm component field identifier is out of bounds"))?;
        std::str::from_utf8(bytes)
            .map_err(|_| format_err!("Wasm component field identifier is not UTF-8"))
    };
    let component = identifier(component_ptr, component_len)?;
    let field = identifier(field_ptr, field_len)?;
    let Some(lane) = caller
        .data()
        .entity_references
        .as_ref()
        .and_then(|frame| frame.native_field(slot, component, field))
    else {
        return Ok(0);
    };
    let fields = &mut caller.data_mut().native_reference_fields;
    let address = (slot, lane);
    let index = fields.iter().position(|&entry| entry == address);
    let Some(token) = u32::try_from(index.unwrap_or(fields.len()))
        .ok()
        .and_then(|index| index.checked_add(1))
    else {
        return Ok(0);
    };
    if index.is_none() {
        fields.push(address);
    }
    Ok(token)
}

fn read_native(mut caller: Caller<'_, Host>, token: u32, output: u32) -> Result<u32> {
    let host = active(&caller)?;
    let Some((slot, lane)) = native_address(host, token) else {
        return Ok(0);
    };
    let Some(value) = host
        .entity_references
        .as_ref()
        .and_then(|frame| frame.native_get(slot, lane))
    else {
        return Ok(0);
    };
    let (tag, words) = encode_value(value);
    write_output(&mut caller, output, words)?;
    Ok(tag)
}

fn read_native_text(
    mut caller: Caller<'_, Host>,
    token: u32,
    output: u32,
    capacity: u32,
) -> Result<i32> {
    let host = active(&caller)?;
    let Some((slot, lane)) = native_address(host, token) else {
        return Ok(-1);
    };
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm component text needs exported memory"))?;
    let (bytes, host) = memory.data_and_store_mut(caller);
    let Some(text) = host
        .entity_references
        .as_ref()
        .and_then(|frame| frame.native_text(slot, lane))
    else {
        return Ok(-1);
    };
    let len = i32::try_from(text.len())?;
    if len == 0 || capacity < len as u32 {
        return Ok(len);
    }
    let output = bytes
        .get_mut(range(output, len as u32))
        .ok_or_else(|| format_err!("Wasm component text output is out of bounds"))?;
    output.copy_from_slice(text.as_bytes());
    Ok(len)
}

fn write_native(
    mut caller: Caller<'_, Host>,
    token: u32,
    tag: u32,
    x: u32,
    y: u32,
    z: u32,
) -> Result<u32> {
    let host = active(&caller)?;
    let Some((slot, lane)) = native_address(host, token) else {
        return Ok(0);
    };
    let Some(value) = decode_value(tag, [x, y, z]) else {
        return Ok(0);
    };
    Ok(u32::from(
        caller
            .data_mut()
            .entity_references
            .as_mut()
            .is_some_and(|frame| frame.native_set(slot, lane, value).is_ok()),
    ))
}

fn native_address(host: &Host, token: u32) -> Option<(usize, usize)> {
    let index = token.checked_sub(1)? as usize;
    host.native_reference_fields.get(index).copied()
}
