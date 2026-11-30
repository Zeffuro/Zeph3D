use wasmtime::{Caller, Linker, Result, ensure, format_err};
use zeph_input::{Action, ActionName, PlayerActions};

use super::{
    Host,
    imports::{active, exported_memory, range},
};

pub(super) const NAMESPACE: &str = "zeph_input_v1";

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(NAMESPACE, "action_state", action_state)?;
    linker.func_wrap(NAMESPACE, "action_strength", action_strength)?;
    Ok(())
}

fn action_state(mut caller: Caller<'_, Host>, player: u32, ptr: u32, len: u32) -> Result<u32> {
    let Some((player, action)) = read(&mut caller, player, ptr, len)? else {
        return Ok(0);
    };
    Ok(u32::from(player.held(action))
        | (u32::from(player.pressed(action)) << 1)
        | (u32::from(player.released(action)) << 2))
}

fn action_strength(mut caller: Caller<'_, Host>, player: u32, ptr: u32, len: u32) -> Result<f32> {
    Ok(
        read(&mut caller, player, ptr, len)?
            .map_or(0.0, |(player, action)| player.strength(action)),
    )
}

fn read<'a>(
    caller: &'a mut Caller<'_, Host>,
    player: u32,
    ptr: u32,
    len: u32,
) -> Result<Option<(&'a PlayerActions, Action)>> {
    active(caller)?;
    ensure!(
        (1..=4).contains(&player),
        "Wasm input player must be 1 through 4"
    );
    ensure!(
        (1..=64).contains(&len),
        "Wasm action name length must be 1 through 64 bytes"
    );
    let memory = exported_memory(caller)
        .ok_or_else(|| format_err!("Wasm input actions require exported memory"))?;
    let bytes = memory
        .data(&*caller)
        .get(range(ptr, len))
        .ok_or_else(|| format_err!("Wasm action name is out of bounds"))?;
    let name = std::str::from_utf8(bytes)
        .map_err(|_| format_err!("Wasm action name must be valid UTF-8"))?;
    let action = match Action::ALL.into_iter().find(|action| action.name() == name) {
        Some(action) => action,
        None => Action::Named(ActionName::new(name).map_err(|error| format_err!("{error}"))?),
    };
    Ok(caller
        .data()
        .input
        .as_ref()
        .filter(|frame| frame.context == zeph_input::Context::Gameplay)
        .map(|frame| (&frame.players[(player - 1) as usize], action)))
}
