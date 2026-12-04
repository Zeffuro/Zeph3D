use wasmtime::{Caller, Linker, Result, ensure, format_err};
use zeph_gameplay::properties::{PropertyKey, PropertyValue};
use zeph_gameplay::script_properties::{
    COMPONENT_ID, MAX_STRING_BYTES, Rule, Slot, Value as DeclaredValue, ValueRef, valid_string,
};

use super::{
    Host,
    imports::{active, exported_memory, range},
};

pub(super) const NAMESPACE: &str = "zeph_entity_properties_v1";
pub(super) const WRITE_IMPORT: &str = "write";

const BOOL: u32 = 1;
const NUMBER: u32 = 2;
const VECTOR3: u32 = 3;
const INTEGER: u32 = 4;
const STRING: u32 = 5;
const ENTITY: u32 = 6;
const ASSET: u32 = 7;
const PREFAB: u32 = 8;
pub(super) const MAX_ID_BYTES: u32 = 64;

#[derive(Default)]
pub(super) struct Writes {
    pub translation: bool,
    pub outline: bool,
}

enum Address {
    Entity(PropertyKey),
    Declared(Slot),
}

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(NAMESPACE, "read", read)?;
    linker.func_wrap(NAMESPACE, WRITE_IMPORT, write)?;
    Ok(())
}

fn read(
    mut caller: Caller<'_, Host>,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
    output: u32,
) -> Result<u32> {
    let Some(properties) = active(&caller)?.entity_properties else {
        return Ok(0);
    };
    let Some(address) = key(
        &mut caller,
        component_ptr,
        component_len,
        field_ptr,
        field_len,
    )?
    else {
        return Ok(0);
    };
    let value = match address {
        Address::Entity(key) => match properties.get(key) {
            None => return Ok(0),
            Some(PropertyValue::Bool(value)) => ValueRef::Bool(value),
            Some(PropertyValue::Number(value)) => ValueRef::Number(value),
            Some(PropertyValue::Vector3(value)) => ValueRef::Vector3(value),
        },
        Address::Declared(slot) => caller
            .data()
            .declared
            .as_ref()
            .expect("resolved declaration")
            .get(slot),
    };
    let (tag, words) = match value {
        ValueRef::Bool(value) => (BOOL, [u32::from(value), 0, 0]),
        ValueRef::Number(value) => (NUMBER, [value.to_bits(), 0, 0]),
        ValueRef::Vector3(value) => (VECTOR3, value.map(f32::to_bits)),
        ValueRef::Integer(value) => (INTEGER, [value as u32, 0, 0]),
        ValueRef::String(value) => (STRING, text_words(Some(value))),
        ValueRef::Entity(value) => (ENTITY, text_words(value)),
        ValueRef::Asset(value) => (ASSET, text_words(value)),
        ValueRef::Prefab(value) => (PREFAB, text_words(value)),
    };
    write_output(&mut caller, output, words)?;
    Ok(tag)
}

fn text_words(value: Option<&str>) -> [u32; 3] {
    [
        value.map_or(0, |text| text.len() as u32),
        u32::from(value.is_some()),
        0,
    ]
}

#[expect(clippy::too_many_arguments, reason = "Wasm import signature")]
fn write(
    mut caller: Caller<'_, Host>,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
    tag: u32,
    x: u32,
    y: u32,
    z: u32,
) -> Result<u32> {
    let Some(mut properties) = active(&caller)?.entity_properties else {
        return Ok(0);
    };
    let Some(address) = key(
        &mut caller,
        component_ptr,
        component_len,
        field_ptr,
        field_len,
    )?
    else {
        return Ok(0);
    };
    let key = match address {
        Address::Entity(key) => key,
        Address::Declared(slot) => return write_declared(&mut caller, slot, tag, [x, y, z]),
    };
    let Some(value) = decode_value(tag, [x, y, z]) else {
        return Ok(0);
    };
    if properties.set(key, value).is_err() {
        return Ok(0);
    }
    let host = caller.data_mut();
    let translation = matches!(key, PropertyKey::Translation);
    let outline = key.is_outline();
    ensure!(
        !translation || host.commands.is_empty(),
        "Wasm update mixed move_actor and entity translation property writes"
    );
    ensure!(
        !outline || !host.legacy_outline_written,
        "Wasm update mixed legacy outline and entity outline property writes"
    );
    host.entity_properties = Some(properties);
    host.entity_property_writes.translation |= translation;
    host.entity_property_writes.outline |= outline;
    Ok(1)
}

pub(super) fn encode_value(value: PropertyValue) -> (u32, [u32; 3]) {
    match value {
        PropertyValue::Bool(value) => (BOOL, [u32::from(value), 0, 0]),
        PropertyValue::Number(value) => (NUMBER, [value.to_bits(), 0, 0]),
        PropertyValue::Vector3(value) => (VECTOR3, value.map(f32::to_bits)),
    }
}

pub(super) fn decode_value(tag: u32, [x, y, z]: [u32; 3]) -> Option<PropertyValue> {
    Some(match tag {
        BOOL if x <= 1 => PropertyValue::Bool(x != 0),
        NUMBER => PropertyValue::Number(f32::from_bits(x)),
        VECTOR3 => PropertyValue::Vector3([x, y, z].map(f32::from_bits)),
        _ => return None,
    })
}

pub(super) fn write_output(
    caller: &mut Caller<'_, Host>,
    output: u32,
    words: [u32; 3],
) -> Result<()> {
    let mut buffer = [0; 12];
    for (bytes, word) in buffer.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
    let memory = exported_memory(caller)
        .ok_or_else(|| format_err!("Wasm entity property needs exported memory"))?;
    memory
        .write(caller, output as usize, &buffer)
        .map_err(|_| format_err!("Wasm entity property output is out of bounds"))
}

fn write_declared(
    caller: &mut Caller<'_, Host>,
    slot: Slot,
    tag: u32,
    [x, y, z]: [u32; 3],
) -> Result<u32> {
    let rule = caller
        .data()
        .declared
        .as_ref()
        .expect("resolved declaration")
        .rule(slot);
    if !rule.writable() {
        return Ok(0);
    }
    let value = match tag {
        BOOL if x <= 1 => DeclaredValue::Bool(x != 0),
        NUMBER => DeclaredValue::Number(f32::from_bits(x)),
        VECTOR3 => DeclaredValue::Vector3([x, y, z].map(f32::from_bits)),
        INTEGER => DeclaredValue::Integer(x as i32),
        STRING if rule == Rule::String && y as usize <= MAX_STRING_BYTES => {
            let memory = exported_memory(caller)
                .ok_or_else(|| format_err!("Wasm entity property needs exported memory"))?;
            let bytes = memory
                .data(&*caller)
                .get(range(x, y))
                .ok_or_else(|| format_err!("Wasm entity property value is out of bounds"))?;
            let text = std::str::from_utf8(bytes)
                .map_err(|_| format_err!("Wasm entity property value is not UTF-8"))?;
            if !valid_string(text) {
                return Ok(0);
            }
            DeclaredValue::String(text.to_owned())
        }
        _ => return Ok(0),
    };
    Ok(u32::from(
        caller
            .data_mut()
            .declared
            .as_mut()
            .expect("resolved declaration")
            .set(slot, value)
            .is_ok(),
    ))
}

fn key(
    caller: &mut Caller<'_, Host>,
    component_ptr: u32,
    component_len: u32,
    field_ptr: u32,
    field_len: u32,
) -> Result<Option<Address>> {
    if !(1..=MAX_ID_BYTES).contains(&component_len) || !(1..=MAX_ID_BYTES).contains(&field_len) {
        return Ok(None);
    }
    let memory = exported_memory(caller)
        .ok_or_else(|| format_err!("Wasm entity property needs exported memory"))?;
    let data = memory.data(&*caller);
    let identifier = |ptr, len| {
        let bytes = data
            .get(range(ptr, len))
            .ok_or_else(|| format_err!("Wasm entity property identifier is out of bounds"))?;
        std::str::from_utf8(bytes)
            .map_err(|_| format_err!("Wasm entity property identifier is not UTF-8"))
    };
    let component = identifier(component_ptr, component_len)?;
    let field = identifier(field_ptr, field_len)?;
    if component == COMPONENT_ID {
        Ok(caller
            .data()
            .declared
            .as_ref()
            .and_then(|instance| instance.slot(field))
            .map(Address::Declared))
    } else {
        Ok(PropertyKey::resolve(component, field).map(Address::Entity))
    }
}
