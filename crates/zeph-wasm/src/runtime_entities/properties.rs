use wasmtime::{Caller, Linker, Result, format_err};
use zeph_gameplay::{
    properties::PropertyKey,
    runtime_entities::{RuntimeEntity, host},
};

use super::NAMESPACE;
use crate::{
    Host,
    entity_properties::{decode_value, encode_value, write_output},
    entity_references::MAX_COMPONENT_IDENTIFIER_BYTES as MAX_ID_BYTES,
    imports::{active, exported_memory, range},
};

pub(super) fn link(linker: &mut Linker<Host>, uses_component_fields: bool) -> Result<()> {
    linker.func_wrap(NAMESPACE, "child", child)?;
    linker.func_wrap(NAMESPACE, "read_property", read_property)?;
    linker.func_wrap(NAMESPACE, "write_property", write_property)?;
    if uses_component_fields {
        linker.func_wrap(NAMESPACE, "has_component", has_component)?;
        linker.func_wrap(
            NAMESPACE,
            "resolve_component_field",
            resolve_component_field,
        )?;
        linker.func_wrap(NAMESPACE, "read_component_field", read_component_field)?;
        linker.func_wrap(NAMESPACE, "read_component_text", read_component_text)?;
        linker.func_wrap(NAMESPACE, "write_component_field", write_component_field)?;
    }
    Ok(())
}

pub(crate) fn is_component_import(name: &str) -> bool {
    matches!(
        name,
        "has_component"
            | "resolve_component_field"
            | "read_component_field"
            | "read_component_text"
            | "write_component_field"
    )
}

fn child(caller: Caller<'_, Host>, token: u64, index: u32) -> Result<u64> {
    active(&caller)?;
    Ok(RuntimeEntity::from_opaque(token)
        .and_then(|entity| host::child(entity, index as usize))
        .map_or(0, RuntimeEntity::opaque))
}

fn read_property(mut caller: Caller<'_, Host>, token: u64, key: u32, output: u32) -> Result<u32> {
    active(&caller)?;
    let (Some(entity), Some(key)) = (
        RuntimeEntity::from_opaque(token),
        PropertyKey::from_wire(key),
    ) else {
        return Ok(0);
    };
    let Some(value) = host::property(entity, key) else {
        return Ok(0);
    };
    let (tag, words) = encode_value(value);
    write_output(&mut caller, output, words)?;
    Ok(tag)
}

fn write_property(
    caller: Caller<'_, Host>,
    token: u64,
    key: u32,
    tag: u32,
    x: u32,
    y: u32,
    z: u32,
) -> Result<u32> {
    active(&caller)?;
    let (Some(entity), Some(key), Some(value)) = (
        RuntimeEntity::from_opaque(token),
        PropertyKey::from_wire(key),
        decode_value(tag, [x, y, z]),
    ) else {
        return Ok(0);
    };
    Ok(u32::from(host::set_property(entity, key, value).is_ok()))
}

fn has_component(
    mut caller: Caller<'_, Host>,
    token: u64,
    component_ptr: u32,
    component_len: u32,
) -> Result<u32> {
    active(&caller)?;
    let Some(entity) = RuntimeEntity::from_opaque(token) else {
        return Ok(0);
    };
    if !(1..=MAX_ID_BYTES).contains(&component_len) {
        return Ok(0);
    }
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm runtime component needs exported memory"))?;
    let component = identifier(memory.data(&caller), component_ptr, component_len)?;
    Ok(u32::from(host::has_component(entity, component)))
}

fn resolve_component_field(
    mut caller: Caller<'_, Host>,
    token: u64,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
) -> Result<u32> {
    active(&caller)?;
    let Some(entity) = RuntimeEntity::from_opaque(token) else {
        return Ok(0);
    };
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm runtime component field needs exported memory"))?;
    let Some((component, field)) = identifiers(
        memory.data(&caller),
        component_ptr,
        component_len,
        field_ptr,
        field_len,
    )?
    else {
        return Ok(0);
    };
    Ok(u32::from(host::has_component_field(
        entity, component, field,
    )))
}

fn read_component_field(
    mut caller: Caller<'_, Host>,
    token: u64,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
    output: u32,
) -> Result<u32> {
    active(&caller)?;
    let Some(entity) = RuntimeEntity::from_opaque(token) else {
        return Ok(0);
    };
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm runtime component field needs exported memory"))?;
    let Some((component, field)) = identifiers(
        memory.data(&caller),
        component_ptr,
        component_len,
        field_ptr,
        field_len,
    )?
    else {
        return Ok(0);
    };
    let Some(value) = host::component_property(entity, component, field) else {
        return Ok(0);
    };
    let (tag, words) = encode_value(value);
    write_output(&mut caller, output, words)?;
    Ok(tag)
}

#[expect(clippy::too_many_arguments, reason = "Wasm import signature")]
fn read_component_text(
    mut caller: Caller<'_, Host>,
    token: u64,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
    output: u32,
    capacity: u32,
) -> Result<i32> {
    active(&caller)?;
    let Some(entity) = RuntimeEntity::from_opaque(token) else {
        return Ok(-1);
    };
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm runtime component text needs exported memory"))?;
    let Some((component, field)) = identifiers(
        memory.data(&caller),
        component_ptr,
        component_len,
        field_ptr,
        field_len,
    )?
    else {
        return Ok(-1);
    };
    // Guest output may overlap either identifier.
    let mut component_buffer = [0; MAX_ID_BYTES as usize];
    let mut field_buffer = [0; MAX_ID_BYTES as usize];
    let component = copy_name(component, &mut component_buffer);
    let field = copy_name(field, &mut field_buffer);
    host::with_component_text(entity, component, field, |text| {
        let Some(text) = text else { return Ok(-1) };
        let len = i32::try_from(text.len())?;
        if len > 0 && len as u32 <= capacity {
            memory
                .write(caller, output as usize, text.as_bytes())
                .map_err(|_| format_err!("Wasm runtime component text output is out of bounds"))?;
        }
        Ok(len)
    })
}

#[expect(clippy::too_many_arguments, reason = "Wasm import signature")]
fn write_component_field(
    mut caller: Caller<'_, Host>,
    token: u64,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
    tag: u32,
    x: u32,
    y: u32,
    z: u32,
) -> Result<u32> {
    active(&caller)?;
    let (Some(entity), Some(value)) = (
        RuntimeEntity::from_opaque(token),
        decode_value(tag, [x, y, z]),
    ) else {
        return Ok(0);
    };
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm runtime component field needs exported memory"))?;
    let Some((component, field)) = identifiers(
        memory.data(&caller),
        component_ptr,
        component_len,
        field_ptr,
        field_len,
    )?
    else {
        return Ok(0);
    };
    Ok(u32::from(
        host::set_component_property(entity, component, field, value).is_ok(),
    ))
}

fn identifiers(
    data: &[u8],
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
) -> Result<Option<(&str, &str)>> {
    if !(1..=MAX_ID_BYTES).contains(&component_len) || !(1..=MAX_ID_BYTES).contains(&field_len) {
        return Ok(None);
    }
    Ok(Some((
        identifier(data, component_ptr, component_len)?,
        identifier(data, field_ptr, field_len)?,
    )))
}

fn identifier(data: &[u8], ptr: u32, len: u32) -> Result<&str> {
    let bytes = data
        .get(range(ptr, len))
        .ok_or_else(|| format_err!("Wasm runtime component field identifier is out of bounds"))?;
    std::str::from_utf8(bytes)
        .map_err(|_| format_err!("Wasm runtime component field identifier is not UTF-8"))
}

fn copy_name<'a>(name: &str, buffer: &'a mut [u8; MAX_ID_BYTES as usize]) -> &'a str {
    let output = &mut buffer[..name.len()];
    output.copy_from_slice(name.as_bytes());
    std::str::from_utf8(output).expect("copied UTF-8 identifier")
}
