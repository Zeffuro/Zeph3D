use wasmtime::{Caller, Linker, Result};
use zeph_gameplay::runtime_entities::{RuntimeEntity, host};

use super::{Host, imports::active};

pub(super) const NAMESPACE: &str = "zeph_world_selection_v1";

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(NAMESPACE, "focused", focused)?;
    linker.func_wrap(NAMESPACE, "activated", activated)?;
    Ok(())
}

fn focused(caller: Caller<'_, Host>) -> Result<u64> {
    active(&caller)?;
    Ok(host::world_selection()
        .and_then(|selection| selection.focused)
        .map_or(0, RuntimeEntity::opaque))
}

fn activated(caller: Caller<'_, Host>) -> Result<u64> {
    active(&caller)?;
    Ok(host::world_selection()
        .and_then(|selection| selection.activated)
        .map_or(0, RuntimeEntity::opaque))
}
