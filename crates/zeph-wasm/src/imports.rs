use wasmtime::{Caller, Extern, Linker, Memory, Result, bail, ensure, format_err};

use super::{Actor, Command, Host};

const NAMESPACE: &str = "zeph_v1";

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(
        NAMESPACE,
        "actor_count",
        |caller: Caller<'_, Host>| -> Result<i32> { Ok(active(&caller)?.actors.len() as i32) },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "actor_at",
        |caller: Caller<'_, Host>, index: i32| -> Result<i32> {
            let host = active(&caller)?;
            host.actors
                .get(index as usize)
                .map(|actor| actor.id as i32)
                .ok_or_else(|| format_err!("Wasm actor index is out of range"))
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "position",
        |caller: Caller<'_, Host>, id: i32, axis: i32| -> Result<f32> {
            let host = active(&caller)?;
            ensure!(
                host.capabilities.read_positions,
                "Wasm position reads are denied"
            );
            let actor = actor(host, id as u32)?;
            actor
                .position
                .get(axis as usize)
                .copied()
                .ok_or_else(|| format_err!("Wasm position axis is out of range"))
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "move_actor",
        |mut caller: Caller<'_, Host>, id: i32, x: f32, y: f32, z: f32| -> Result<()> {
            let host = active(&caller)?;
            ensure!(host.capabilities.move_actors, "Wasm actor moves are denied");
            let id = id as u32;
            ensure!(actor(host, id)?.movable, "Wasm actor {id} cannot move");
            let position = [x, y, z];
            ensure!(
                position
                    .iter()
                    .all(|value| (-100.0..=100.0).contains(value)),
                "invalid Wasm move position"
            );
            ensure!(
                !host.commands.iter().any(|command| command.id == id),
                "duplicate Wasm move for actor {id}"
            );
            ensure!(
                !host.entity_property_writes.translation,
                "Wasm update mixed move_actor and entity translation property writes"
            );
            caller.data_mut().commands.push(Command { id, position });
            Ok(())
        },
    )?;
    Ok(())
}

pub(super) fn active<'a>(caller: &'a Caller<'_, Host>) -> Result<&'a Host> {
    let host = caller.data();
    ensure!(
        host.updating,
        "Wasm capabilities are available only during update"
    );
    Ok(host)
}

pub(super) fn exported_memory(caller: &mut Caller<'_, Host>) -> Option<Memory> {
    caller.get_export("memory").and_then(Extern::into_memory)
}

pub(super) fn range(ptr: u32, len: u32) -> std::ops::Range<usize> {
    ptr as usize..(ptr as usize).saturating_add(len as usize)
}

fn actor(host: &Host, id: u32) -> Result<&Actor> {
    if let Some(actor) = host.actors.iter().find(|actor| actor.id == id) {
        return Ok(actor);
    }
    bail!("unknown Wasm actor {id}")
}
