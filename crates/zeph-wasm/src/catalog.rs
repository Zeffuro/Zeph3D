use wasmtime::{Caller, Linker, Result, format_err};
use zeph_gameplay::{GameplayCatalog, valid_gameplay_name};

use super::{
    Host,
    imports::{active, exported_memory, range},
};

pub(super) const NAMESPACE: &str = "zeph_catalog_v1";

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(
        NAMESPACE,
        "read_item",
        |caller: Caller<'_, Host>, ptr, len, out, capacity| {
            read(caller, ptr, len, out, capacity, |catalog, id| {
                let row = catalog.items().get(id)?;
                Some([row.name.as_str(), &row.description])
            })
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "read_quest",
        |caller: Caller<'_, Host>, ptr, len, out, capacity| {
            read(caller, ptr, len, out, capacity, |catalog, id| {
                let row = catalog.quests().get(id)?;
                Some([
                    row.title.as_str(),
                    &row.objective,
                    row.required_item.as_deref().unwrap_or_default(),
                    row.dialogue.as_deref().unwrap_or_default(),
                ])
            })
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "read_quest_stage",
        |caller: Caller<'_, Host>, ptr, len, index: u32, out, capacity| {
            read(caller, ptr, len, out, capacity, |catalog, id| {
                let stage = catalog.quests().get(id)?.stages.get(index as usize)?;
                Some([
                    stage.id.as_str(),
                    &stage.objective,
                    &stage.signal,
                    stage.required_item.as_deref().unwrap_or_default(),
                ])
            })
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "read_dialogue",
        |caller: Caller<'_, Host>, ptr, len, out, capacity| {
            read(caller, ptr, len, out, capacity, |catalog, id| {
                let row = catalog.dialogues().get(id)?;
                Some([
                    row.speaker.as_str(),
                    &row.text,
                    row.next.as_deref().unwrap_or_default(),
                ])
            })
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "read_dialogue_choice",
        |caller: Caller<'_, Host>, ptr, len, index: u32, out, capacity| {
            read(caller, ptr, len, out, capacity, |catalog, id| {
                let choice = catalog.dialogues().get(id)?.choices.get(index as usize)?;
                Some([choice.id.as_str(), &choice.label, &choice.next])
            })
        },
    )?;
    Ok(())
}

fn read<const N: usize>(
    mut caller: Caller<'_, Host>,
    ptr: u32,
    len: u32,
    out: u32,
    capacity: u32,
    lookup: impl for<'a> FnOnce(&'a GameplayCatalog, &str) -> Option<[&'a str; N]>,
) -> Result<i32> {
    active(&caller)?;
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm gameplay catalog requires exported memory"))?;
    let (bytes, host) = memory.data_and_store_mut(caller);
    let id = bytes
        .get(range(ptr, len))
        .filter(|id| valid_gameplay_name(id))
        .ok_or_else(|| format_err!("invalid Wasm gameplay catalog ID pointer or contents"))?;
    let id = std::str::from_utf8(id).expect("validated ASCII catalog ID");
    let Some(fields) = host
        .catalog
        .as_ref()
        .and_then(|catalog| lookup(catalog, id))
    else {
        return Ok(-1);
    };
    let size = fields.iter().map(|field| 2 + field.len()).sum::<usize>();
    if capacity as usize >= size {
        let mut output = bytes
            .get_mut(range(out, size as u32))
            .ok_or_else(|| format_err!("Wasm gameplay catalog output is out of bounds"))?;
        for field in fields {
            // Catalog limits keep the UTF-8 length within the v1 field prefix.
            let (length, rest) = output.split_at_mut(2);
            length.copy_from_slice(&(field.len() as u16).to_le_bytes());
            let (text, rest) = rest.split_at_mut(field.len());
            text.copy_from_slice(field.as_bytes());
            output = rest;
        }
    }
    Ok(size as i32)
}
