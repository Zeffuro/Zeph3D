use std::collections::BTreeMap;

use wasmtime::{Caller, Linker, Memory, Result, bail, ensure, format_err};
use zeph_asset::AssetId;
use zeph_gameplay::script_properties::ValueRef;

use super::{
    Host,
    imports::{active, exported_memory, range},
};

const NAMESPACE: &str = "zeph_properties_v1";
const MAX_NAME: usize = 32;
const MAX_TEXT_CHARS: usize = 256;
const MAX_ENTITY_ID_BYTES: usize = 64;
const MAX_FIELDS: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum PropertyValue {
    Number(f32),
    Bool(bool),
    Integer(i32),
    String(String),
    Vector3([f32; 3]),
    Entity(Option<String>),
    Asset(Option<AssetId>),
}

pub(super) fn validate(properties: &BTreeMap<String, PropertyValue>) -> anyhow::Result<()> {
    anyhow::ensure!(properties.len() <= MAX_FIELDS, "too many Wasm properties");
    for (name, value) in properties {
        anyhow::ensure!(
            valid_name(name.as_bytes()),
            "invalid Wasm property name {name:?}"
        );
        anyhow::ensure!(
            match value {
                PropertyValue::Number(value) => value.is_finite(),
                PropertyValue::Vector3(value) => value.iter().all(|axis| axis.is_finite()),
                PropertyValue::String(value) => {
                    value.chars().count() <= MAX_TEXT_CHARS && !value.chars().any(char::is_control)
                }
                PropertyValue::Entity(Some(id)) => {
                    !id.is_empty()
                        && id.len() <= MAX_ENTITY_ID_BYTES
                        && id.bytes().all(|byte| {
                            byte.is_ascii_lowercase()
                                || byte.is_ascii_digit()
                                || matches!(byte, b'-' | b'_')
                        })
                }
                PropertyValue::Asset(Some(id)) => id.as_str().contains('/'),
                _ => true,
            },
            "invalid Wasm property value for {name:?}"
        );
    }
    Ok(())
}

fn valid_name(name: &[u8]) -> bool {
    name.len() <= MAX_NAME
        && name.first().is_some_and(u8::is_ascii_lowercase)
        && name
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
}

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(
        NAMESPACE,
        "property_f32",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> Result<f32> {
            match property(&mut caller, ptr, len)? {
                ValueRef::Number(value) => Ok(value),
                _ => bail!("expected a number Wasm property"),
            }
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "property_bool",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> Result<i32> {
            match property(&mut caller, ptr, len)? {
                ValueRef::Bool(value) => Ok(i32::from(value)),
                _ => bail!("expected a boolean Wasm property"),
            }
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "property_i32",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> Result<i32> {
            match property(&mut caller, ptr, len)? {
                ValueRef::Integer(value) => Ok(value),
                _ => bail!("expected an integer Wasm property"),
            }
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "property_vec3",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32, axis: u32| -> Result<f32> {
            match property(&mut caller, ptr, len)? {
                ValueRef::Vector3(value) => value
                    .get(axis as usize)
                    .copied()
                    .ok_or_else(|| format_err!("Wasm property vector axis is out of range")),
                _ => bail!("expected a vector Wasm property"),
            }
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "property_string",
        |mut caller: Caller<'_, Host>,
         ptr: u32,
         len: u32,
         out: u32,
         capacity: u32|
         -> Result<u32> {
            let memory = memory(&mut caller)?;
            let (bytes, host) = memory.data_and_store_mut(caller);
            let ValueRef::String(value) = lookup(bytes, host, ptr, len)? else {
                bail!("expected a string Wasm property");
            };
            copy_value(bytes, value, out, capacity, "string")
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "property_entity",
        |mut caller: Caller<'_, Host>,
         ptr: u32,
         len: u32,
         out: u32,
         capacity: u32|
         -> Result<u32> {
            let memory = memory(&mut caller)?;
            let (bytes, host) = memory.data_and_store_mut(caller);
            match lookup(bytes, host, ptr, len)? {
                ValueRef::Entity(Some(id)) => copy_value(bytes, id, out, capacity, "entity"),
                ValueRef::Entity(None) => Ok(0),
                _ => bail!("expected an entity Wasm property"),
            }
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "property_asset",
        |mut caller: Caller<'_, Host>,
         ptr: u32,
         len: u32,
         out: u32,
         capacity: u32|
         -> Result<u32> {
            let memory = memory(&mut caller)?;
            let (bytes, host) = memory.data_and_store_mut(caller);
            match lookup(bytes, host, ptr, len)? {
                ValueRef::Asset(Some(id)) => copy_value(bytes, id, out, capacity, "asset"),
                ValueRef::Asset(None) => Ok(0),
                _ => bail!("expected an asset Wasm property"),
            }
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "property_prefab",
        |mut caller: Caller<'_, Host>,
         ptr: u32,
         len: u32,
         out: u32,
         capacity: u32|
         -> Result<u32> {
            let memory = memory(&mut caller)?;
            let (bytes, host) = memory.data_and_store_mut(caller);
            match lookup(bytes, host, ptr, len)? {
                ValueRef::Prefab(Some(id)) => copy_value(bytes, id, out, capacity, "prefab"),
                ValueRef::Prefab(None) => Ok(0),
                _ => bail!("expected a prefab Wasm property"),
            }
        },
    )?;
    Ok(())
}

fn copy_value(bytes: &mut [u8], value: &str, out: u32, capacity: u32, kind: &str) -> Result<u32> {
    if capacity != 0 {
        ensure!(
            capacity as usize >= value.len(),
            "Wasm property {kind} buffer is too small"
        );
        let output = bytes
            .get_mut(range(out, value.len() as u32))
            .ok_or_else(|| format_err!("Wasm property {kind} output is out of bounds"))?;
        output.copy_from_slice(value.as_bytes());
    }
    Ok(value.len() as u32)
}

fn memory(caller: &mut Caller<'_, Host>) -> Result<Memory> {
    ensure!(
        {
            let host = active(caller)?;
            host.properties.is_some() || host.declared.is_some()
        },
        "Wasm property reads require an entity with configured properties"
    );
    exported_memory(caller)
        .ok_or_else(|| format_err!("Wasm property reads require exported memory"))
}

fn property<'a>(caller: &'a mut Caller<'_, Host>, ptr: u32, len: u32) -> Result<ValueRef<'a>> {
    let memory = memory(caller)?;
    lookup(memory.data(&*caller), caller.data(), ptr, len)
}

fn lookup<'a>(bytes: &[u8], host: &'a Host, ptr: u32, len: u32) -> Result<ValueRef<'a>> {
    ensure!(
        len as usize <= MAX_NAME,
        "Wasm property name exceeds its size limit"
    );
    let name = bytes
        .get(range(ptr, len))
        .filter(|name| valid_name(name))
        .ok_or_else(|| format_err!("invalid Wasm property name pointer or contents"))?;
    let name = std::str::from_utf8(name).expect("validated ASCII name");
    if let Some(properties) = &host.declared
        && let Some(slot) = properties.slot(name)
    {
        return Ok(properties.get(slot));
    }
    host.properties
        .as_ref()
        .and_then(|values| values.get(name))
        .map(|value| match value {
            PropertyValue::Number(value) => ValueRef::Number(*value),
            PropertyValue::Bool(value) => ValueRef::Bool(*value),
            PropertyValue::Integer(value) => ValueRef::Integer(*value),
            PropertyValue::String(value) => ValueRef::String(value),
            PropertyValue::Vector3(value) => ValueRef::Vector3(*value),
            PropertyValue::Entity(value) => ValueRef::Entity(value.as_deref()),
            PropertyValue::Asset(value) => ValueRef::Asset(value.as_ref().map(AssetId::as_str)),
        })
        .ok_or_else(|| format_err!("unknown Wasm property {name:?}"))
}

#[cfg(test)]
#[test]
fn failed_property_copy_leaves_the_buffer_untouched() {
    let mut output = [b'?'; 4];
    assert!(copy_value(&mut output, "door", 0, 3, "entity").is_err());
    assert_eq!(output, [b'?'; 4]);
    assert!(copy_value(&mut output, "door", 1, 4, "entity").is_err());
    assert_eq!(output, [b'?'; 4]);
}
