use wasmtime::{Caller, Linker, Memory, Result, ensure, format_err};
use zeph_gameplay::valid_gameplay_name;

use super::{
    Host,
    imports::{active, exported_memory, range},
};

pub(super) const NAMESPACE: &str = "zeph_ui_v1";

#[derive(Clone, Copy)]
enum WidgetFlag {
    Visible,
    Enabled,
}

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(
        NAMESPACE,
        "event_count",
        |caller: Caller<'_, Host>| -> Result<i32> {
            i32::try_from(active_ui(&caller)?.ui_events.len())
                .map_err(|_| format_err!("too many Wasm UI events"))
        },
    )?;
    linker.func_wrap(NAMESPACE, "read_event_name", read_event_name)?;
    for (read_name, write_name, flag) in [
        ("read_visible", "write_visible", WidgetFlag::Visible),
        ("read_enabled", "write_enabled", WidgetFlag::Enabled),
    ] {
        linker.func_wrap(
            NAMESPACE,
            read_name,
            move |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> Result<i32> {
                read(&mut caller, ptr, len, flag)
            },
        )?;
        linker.func_wrap(
            NAMESPACE,
            write_name,
            move |mut caller: Caller<'_, Host>, ptr: u32, len: u32, value: i32| -> Result<()> {
                write(&mut caller, ptr, len, flag, value)
            },
        )?;
    }
    Ok(())
}

fn active_ui<'a>(caller: &'a Caller<'_, Host>) -> Result<&'a Host> {
    let host = active(caller)?;
    ensure!(
        host.ui_widgets.is_some(),
        "Wasm UI widgets require an attached scene script"
    );
    Ok(host)
}

fn memory(caller: &mut Caller<'_, Host>) -> Result<Memory> {
    active_ui(caller)?;
    exported_memory(caller).ok_or_else(|| format_err!("Wasm UI widgets require exported memory"))
}

fn read_event_name(
    mut caller: Caller<'_, Host>,
    index: u32,
    out: u32,
    capacity: u32,
) -> Result<i32> {
    let index = index as usize;
    let Some(event) = active_ui(&caller)?.ui_events.get(index) else {
        return Ok(-1);
    };
    let len =
        i32::try_from(event.name.len()).map_err(|_| format_err!("Wasm UI event name too long"))?;
    if len > 0 && capacity >= len as u32 {
        let memory = exported_memory(&mut caller)
            .ok_or_else(|| format_err!("Wasm UI events require exported memory"))?;
        let (bytes, host) = memory.data_and_store_mut(&mut caller);
        let output = bytes
            .get_mut(range(out, len as u32))
            .ok_or_else(|| format_err!("Wasm UI event name output is out of bounds"))?;
        output.copy_from_slice(host.ui_events[index].name.as_bytes());
    }
    Ok(len)
}

fn name(bytes: &[u8], ptr: u32, len: u32) -> Result<&str> {
    let name = bytes
        .get(range(ptr, len))
        .filter(|name| valid_gameplay_name(name))
        .ok_or_else(|| format_err!("invalid Wasm UI widget name pointer or contents"))?;
    Ok(std::str::from_utf8(name).expect("validated ASCII name"))
}

fn read(caller: &mut Caller<'_, Host>, ptr: u32, len: u32, flag: WidgetFlag) -> Result<i32> {
    let memory = memory(caller)?;
    let name = name(memory.data(&*caller), ptr, len)?;
    let host = caller.data();
    let Some(mut state) = host
        .ui_widgets
        .as_ref()
        .and_then(|widgets| widgets.get(name))
        .copied()
    else {
        return Ok(-1);
    };
    if let Some(patch) = host.ui_writes.get(name) {
        patch.apply(&mut state);
    }
    Ok(i32::from(match flag {
        WidgetFlag::Visible => state.visible,
        WidgetFlag::Enabled => state.enabled,
    }))
}

fn write(
    caller: &mut Caller<'_, Host>,
    ptr: u32,
    len: u32,
    flag: WidgetFlag,
    value: i32,
) -> Result<()> {
    let memory = memory(caller)?;
    ensure!(
        (0..=1).contains(&value),
        "Wasm UI widget state must be 0 or 1"
    );
    let (bytes, host) = memory.data_and_store_mut(caller);
    let name = name(bytes, ptr, len)?;
    ensure!(
        host.ui_widgets
            .as_ref()
            .is_some_and(|widgets| widgets.contains_key(name)),
        "unknown Wasm UI widget {name:?}"
    );
    let patch = host.ui_writes.entry(name.into()).or_default();
    match flag {
        WidgetFlag::Visible => patch.visible = Some(value == 1),
        WidgetFlag::Enabled => patch.enabled = Some(value == 1),
    }
    Ok(())
}
