use wasmtime::{Caller, Linker, Memory, Result, bail, ensure, format_err};
use zeph_gameplay::{GameplayNumber, GameplayValue, valid_gameplay_reference, valid_gameplay_text};

use super::{
    Host,
    imports::{active, exported_memory, range},
};

mod items;

pub(super) const NAMESPACE: &str = "zeph_gameplay_v1";

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(
        NAMESPACE,
        "read_number",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> Result<f64> {
            Ok(read(&mut caller, ptr, len)?
                .and_then(GameplayValue::number)
                .unwrap_or(f64::NAN))
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "read_integer",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> Result<i64> {
            Ok(read(&mut caller, ptr, len)?
                .and_then(GameplayValue::integer)
                .map_or(i64::MIN, i64::from))
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "write_number",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32, value: f64| -> Result<()> {
            let value = GameplayNumber::try_from(value).map_err(|error| format_err!("{error}"))?;
            write(&mut caller, ptr, len, GameplayValue::Number(value))
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "read_toggle",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> Result<i32> {
            Ok(match read(&mut caller, ptr, len)? {
                Some(GameplayValue::Toggle(value)) => i32::from(*value),
                _ => -1,
            })
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "read_text",
        |mut caller: Caller<'_, Host>,
         ptr: u32,
         len: u32,
         out: u32,
         capacity: u32|
         -> Result<i32> {
            let memory = scene_memory(&mut caller)?;
            let (bytes, host) = memory.data_and_store_mut(caller);
            let name = name(bytes, ptr, len)?;
            let Some(GameplayValue::Text(value)) = value(host, name) else {
                return Ok(-1);
            };
            if !value.is_empty() && capacity as usize >= value.len() {
                let output = bytes
                    .get_mut(range(out, value.len() as u32))
                    .ok_or_else(|| format_err!("Wasm gameplay text output is out of bounds"))?;
                output.copy_from_slice(value.as_bytes());
            }
            Ok(value.len() as i32)
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "write_integer",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32, value: i32| -> Result<()> {
            write(&mut caller, ptr, len, GameplayValue::Integer(value))
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "write_toggle",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32, value: i32| -> Result<()> {
            ensure!(
                (0..=1).contains(&value),
                "Wasm gameplay toggle must be 0 or 1"
            );
            write(&mut caller, ptr, len, GameplayValue::Toggle(value == 1))
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "write_text",
        |mut caller: Caller<'_, Host>,
         ptr: u32,
         len: u32,
         text: u32,
         text_len: u32|
         -> Result<()> {
            let memory = scene_memory(&mut caller)?;
            let (bytes, host) = memory.data_and_store_mut(caller);
            let name = name(bytes, ptr, len)?;
            let text = bytes
                .get(range(text, text_len))
                .filter(|text| valid_gameplay_text(text))
                .ok_or_else(|| format_err!("invalid Wasm gameplay text pointer or contents"))?;
            stage(
                host,
                name,
                GameplayValue::Text(
                    std::str::from_utf8(text)
                        .expect("validated ASCII text")
                        .into(),
                ),
            )
        },
    )?;
    items::link(linker)?;
    Ok(())
}

fn scene_memory(caller: &mut Caller<'_, Host>) -> Result<Memory> {
    ensure!(
        active(caller)?.scene_values.is_some(),
        "Wasm gameplay variables require an attached scene script"
    );
    exported_memory(caller)
        .ok_or_else(|| format_err!("Wasm gameplay variables require exported memory"))
}

fn name(bytes: &[u8], ptr: u32, len: u32) -> Result<&str> {
    let name = bytes
        .get(range(ptr, len))
        .filter(|name| valid_gameplay_reference(name))
        .ok_or_else(|| format_err!("invalid Wasm gameplay variable name pointer or contents"))?;
    Ok(std::str::from_utf8(name).expect("validated ASCII name"))
}

fn value<'a>(host: &'a Host, name: &str) -> Option<&'a GameplayValue> {
    host.gameplay_writes
        .get(name)
        .or_else(|| host.scene_values.as_ref()?.get(name))
}

fn read<'a>(
    caller: &'a mut Caller<'_, Host>,
    ptr: u32,
    len: u32,
) -> Result<Option<&'a GameplayValue>> {
    let memory = scene_memory(caller)?;
    let name = name(memory.data(&*caller), ptr, len)?;
    Ok(value(caller.data(), name))
}

fn write(caller: &mut Caller<'_, Host>, ptr: u32, len: u32, value: GameplayValue) -> Result<()> {
    let memory = scene_memory(caller)?;
    let (bytes, host) = memory.data_and_store_mut(caller);
    stage(host, name(bytes, ptr, len)?, value)
}

fn stage(host: &mut Host, name: &str, value: GameplayValue) -> Result<()> {
    let Some(initial) = host
        .scene_values
        .as_ref()
        .and_then(|values| values.get(name))
    else {
        bail!("undeclared Wasm gameplay variable {name:?}");
    };
    ensure!(
        std::mem::discriminant(initial) == std::mem::discriminant(&value),
        "Wasm gameplay variable {name:?} expects {}",
        initial.type_label()
    );
    host.gameplay_writes.insert(name.into(), value);
    Ok(())
}
