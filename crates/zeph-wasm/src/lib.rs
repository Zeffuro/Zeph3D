use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow, ensure};
use wasmtime::{
    Config, Engine, InstancePre, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};
use zeph_asset::MAX_WASM_PLUGIN_BYTES;

mod imports;

const FUEL: u64 = 20_000;
const MEMORY_BYTES: usize = 2 * 1024 * 1024;
const MAX_ACTORS: usize = 64;

#[derive(Clone, Copy, Debug, Default)]
pub struct Capabilities {
    pub read_positions: bool,
    pub move_actors: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Actor {
    pub id: u32,
    pub position: [f32; 3],
    pub movable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Command {
    pub id: u32,
    pub position: [f32; 3],
}

pub struct PluginEngine(Engine);

impl PluginEngine {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config
            .consume_fuel(true)
            .max_wasm_stack(128 * 1024)
            .wasm_memory64(false)
            .wasm_multi_memory(false)
            .memory_reservation(MEMORY_BYTES as u64)
            .memory_reservation_for_growth(0);
        Ok(Self(Engine::new(&config)?))
    }

    pub fn compile(&self, bytes: &[u8]) -> Result<PluginModule> {
        ensure!(
            bytes.len() <= MAX_WASM_PLUGIN_BYTES,
            "Wasm plugin exceeds the asset size limit"
        );
        let module = Module::from_binary(&self.0, bytes)
            .map_err(|error| guest_error("compile Wasm plugin", error))?;
        let mut linker = Linker::new(&self.0);
        imports::link(&mut linker)?;
        let instance = linker
            .instantiate_pre(&module)
            .map_err(|error| guest_error("link Wasm plugin", error))?;
        Ok(PluginModule(instance))
    }
}

pub struct PluginModule(InstancePre<Host>);

impl PluginModule {
    pub fn instantiate(&self, capabilities: Capabilities) -> Result<Plugin> {
        let mut store = Store::new(
            self.0.module().engine(),
            Host {
                limits: StoreLimitsBuilder::new()
                    .memory_size(MEMORY_BYTES)
                    .memories(1)
                    .table_elements(1024)
                    .tables(1)
                    .instances(1)
                    .trap_on_grow_failure(true)
                    .build(),
                capabilities,
                actors: Vec::new(),
                commands: Vec::new(),
                updating: false,
            },
        );
        store.limiter(|host| &mut host.limits);
        store.set_fuel(FUEL)?;
        let instance = self
            .0
            .instantiate(&mut store)
            .map_err(|error| guest_error("start Wasm plugin", error))?;
        let abi_version = instance
            .get_typed_func::<(), i32>(&mut store, "abi_version")
            .map_err(|error| guest_error("find Wasm plugin ABI version", error))?;
        let update = instance
            .get_typed_func::<i64, ()>(&mut store, "update")
            .map_err(|error| guest_error("find Wasm plugin update", error))?;
        let version = abi_version
            .call(&mut store, ())
            .map_err(|error| guest_error("query Wasm plugin ABI version", error))?;
        ensure!(
            version == 1,
            "unsupported Wasm plugin ABI version {version}"
        );
        Ok(Plugin {
            store,
            update,
            faulted: false,
        })
    }
}

pub struct Plugin {
    store: Store<Host>,
    update: TypedFunc<i64, ()>,
    faulted: bool,
}

impl Plugin {
    pub fn new(bytes: &[u8], capabilities: Capabilities) -> Result<Self> {
        static ENGINE: OnceLock<Result<PluginEngine>> = OnceLock::new();
        let engine = ENGINE
            .get_or_init(PluginEngine::new)
            .as_ref()
            .map_err(|error| anyhow!("create Wasm plugin engine: {error:#}"))?;
        engine.compile(bytes)?.instantiate(capabilities)
    }

    pub fn step(&mut self, tick: u64, actors: &[Actor]) -> Result<&[Command]> {
        ensure!(!self.faulted, "Wasm plugin instance faulted");
        ensure!(actors.len() <= MAX_ACTORS, "too many Wasm plugin actors");
        let tick = i64::try_from(tick).context("Wasm plugin tick exceeds ABI range")?;
        for (index, actor) in actors.iter().enumerate() {
            ensure!(
                !actors[..index].iter().any(|other| other.id == actor.id),
                "duplicate Wasm plugin actor {}",
                actor.id
            );
            ensure!(
                actor.position.iter().all(|value| value.is_finite()),
                "invalid Wasm plugin actor position"
            );
        }

        self.store.set_fuel(FUEL)?;
        let host = self.store.data_mut();
        host.actors.extend_from_slice(actors);
        host.commands.clear();
        host.updating = true;
        let result = self.update.call(&mut self.store, tick);
        let host = self.store.data_mut();
        host.updating = false;
        host.actors.clear();
        if let Err(error) = result {
            host.commands.clear();
            // A trapped guest may have changed its own memory or globals.
            self.faulted = true;
            return Err(guest_error("update Wasm plugin", error));
        }
        Ok(&host.commands)
    }
}

struct Host {
    limits: StoreLimits,
    capabilities: Capabilities,
    actors: Vec<Actor>,
    commands: Vec<Command>,
    updating: bool,
}

fn guest_error(action: &str, error: wasmtime::Error) -> anyhow::Error {
    anyhow!("{action}: {}", format!("{error:#}").escape_debug())
}

#[cfg(test)]
mod tests;
