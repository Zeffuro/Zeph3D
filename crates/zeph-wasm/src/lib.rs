use std::{collections::BTreeMap, sync::OnceLock};

use anyhow::{Context, Result, anyhow, ensure};
use wasmtime::{
    Config, Engine, InstancePre, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};
use zeph_asset::MAX_WASM_PLUGIN_BYTES;
use zeph_gameplay::{
    GameplayCatalog, GameplayValue, UiActivation, UiWidgetPatches, UiWidgetStates,
};
use zeph_input::InputFrame;

mod catalog;
mod gameplay;
mod imports;
mod input;
mod properties;
mod ui_widgets;

pub use properties::PropertyValue;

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
        properties::link(&mut linker)?;
        let uses_gameplay = module
            .imports()
            .any(|import| import.module() == gameplay::NAMESPACE);
        if uses_gameplay {
            gameplay::link(&mut linker)?;
        }
        let uses_catalog = module
            .imports()
            .any(|import| import.module() == catalog::NAMESPACE);
        if uses_catalog {
            catalog::link(&mut linker)?;
        }
        let uses_input = module
            .imports()
            .any(|import| import.module() == input::NAMESPACE);
        if uses_input {
            input::link(&mut linker)?;
        }
        let uses_ui = module
            .imports()
            .any(|import| import.module() == ui_widgets::NAMESPACE);
        if uses_ui {
            ui_widgets::link(&mut linker)?;
        }
        let uses_ui_events = module.imports().any(|import| {
            import.module() == ui_widgets::NAMESPACE
                && matches!(import.name(), "event_count" | "read_event_name")
        });
        let instance = linker
            .instantiate_pre(&module)
            .map_err(|error| guest_error("link Wasm plugin", error))?;
        Ok(PluginModule {
            instance,
            uses_gameplay,
            uses_catalog,
            uses_input,
            uses_ui,
            uses_ui_events,
        })
    }
}

pub struct PluginModule {
    instance: InstancePre<Host>,
    uses_gameplay: bool,
    uses_catalog: bool,
    uses_input: bool,
    uses_ui: bool,
    uses_ui_events: bool,
}

impl PluginModule {
    pub fn uses_gameplay_catalog(&self) -> bool {
        self.uses_catalog
    }

    pub fn uses_action_input(&self) -> bool {
        self.uses_input
    }

    pub fn instantiate(&self, capabilities: Capabilities) -> Result<Plugin> {
        self.instantiate_with_properties(capabilities, None)
    }

    pub fn instantiate_with_properties(
        &self,
        capabilities: Capabilities,
        properties: Option<BTreeMap<String, PropertyValue>>,
    ) -> Result<Plugin> {
        if let Some(properties) = &properties {
            properties::validate(properties)?;
        }
        let mut store = Store::new(
            self.instance.module().engine(),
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
                properties,
                actors: Vec::new(),
                commands: Vec::new(),
                scene_values: None,
                catalog: None,
                gameplay_writes: BTreeMap::new(),
                input: None,
                ui_widgets: None,
                ui_events: Vec::new(),
                ui_writes: UiWidgetPatches::new(),
                updating: false,
            },
        );
        store.limiter(|host| &mut host.limits);
        store.set_fuel(FUEL)?;
        let instance = self
            .instance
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
            uses_gameplay: self.uses_gameplay,
            uses_catalog: self.uses_catalog,
            uses_input: self.uses_input,
            uses_ui: self.uses_ui,
            uses_ui_events: self.uses_ui_events,
            faulted: false,
        })
    }
}

pub struct Plugin {
    store: Store<Host>,
    update: TypedFunc<i64, ()>,
    uses_gameplay: bool,
    uses_catalog: bool,
    uses_input: bool,
    uses_ui: bool,
    uses_ui_events: bool,
    faulted: bool,
}

impl Plugin {
    pub fn set_gameplay_catalog(&mut self, catalog: Option<&GameplayCatalog>) {
        if self.uses_catalog {
            self.store.data_mut().catalog = catalog.cloned();
        }
    }

    pub fn new(bytes: &[u8], capabilities: Capabilities) -> Result<Self> {
        static ENGINE: OnceLock<Result<PluginEngine>> = OnceLock::new();
        let engine = ENGINE
            .get_or_init(PluginEngine::new)
            .as_ref()
            .map_err(|error| anyhow!("create Wasm plugin engine: {error:#}"))?;
        engine.compile(bytes)?.instantiate(capabilities)
    }

    pub fn step(&mut self, tick: u64, actors: &[Actor]) -> Result<&[Command]> {
        Ok(&self
            .step_inner(tick, actors, None, None, &[], None)?
            .commands)
    }

    pub fn step_with_gameplay(
        &mut self,
        tick: u64,
        actors: &[Actor],
        values: &mut BTreeMap<String, GameplayValue>,
    ) -> Result<(&[Command], BTreeMap<String, GameplayValue>)> {
        let host = self.step_inner(tick, actors, Some(values), None, &[], None)?;
        Ok((&host.commands, std::mem::take(&mut host.gameplay_writes)))
    }

    pub fn step_with_gameplay_ui(
        &mut self,
        tick: u64,
        actors: &[Actor],
        values: &mut BTreeMap<String, GameplayValue>,
        ui: &mut UiWidgetStates,
    ) -> Result<(&[Command], BTreeMap<String, GameplayValue>, UiWidgetPatches)> {
        self.step_with_ui_events(tick, actors, values, ui, &[])
    }

    pub fn step_with_ui_events(
        &mut self,
        tick: u64,
        actors: &[Actor],
        values: &mut BTreeMap<String, GameplayValue>,
        ui: &mut UiWidgetStates,
        events: &[UiActivation],
    ) -> Result<(&[Command], BTreeMap<String, GameplayValue>, UiWidgetPatches)> {
        self.step_with_scene_input(tick, actors, values, ui, events, None)
    }

    pub fn step_with_scene_input(
        &mut self,
        tick: u64,
        actors: &[Actor],
        values: &mut BTreeMap<String, GameplayValue>,
        ui: &mut UiWidgetStates,
        events: &[UiActivation],
        input: Option<&mut InputFrame>,
    ) -> Result<(&[Command], BTreeMap<String, GameplayValue>, UiWidgetPatches)> {
        let host = self.step_inner(tick, actors, Some(values), Some(ui), events, input)?;
        Ok((
            &host.commands,
            std::mem::take(&mut host.gameplay_writes),
            std::mem::take(&mut host.ui_writes),
        ))
    }

    fn step_inner(
        &mut self,
        tick: u64,
        actors: &[Actor],
        mut values: Option<&mut BTreeMap<String, GameplayValue>>,
        mut ui: Option<&mut UiWidgetStates>,
        events: &[UiActivation],
        mut input: Option<&mut InputFrame>,
    ) -> Result<&mut Host> {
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
        if self.uses_gameplay {
            host.scene_values = values.as_deref_mut().map(std::mem::take);
        }
        if self.uses_input {
            host.input = input.as_deref_mut().map(std::mem::take);
        }
        if self.uses_ui {
            host.ui_widgets = ui.as_deref_mut().map(std::mem::take);
        }
        if self.uses_ui_events {
            host.ui_events.extend_from_slice(events);
        }
        host.updating = true;
        let result = self.update.call(&mut self.store, tick);
        let host = self.store.data_mut();
        host.updating = false;
        host.actors.clear();
        host.ui_events.clear();
        if let Some(scene_values) = host.scene_values.take() {
            *values.expect("scene variable storage was moved into the host") = scene_values;
        }
        if let Some(frame) = host.input.take() {
            *input.expect("input frame was moved into the host") = frame;
        }
        if let Some(widgets) = host.ui_widgets.take() {
            *ui.expect("UI widget storage was moved into the host") = widgets;
        }
        if let Err(error) = result {
            host.commands.clear();
            host.gameplay_writes.clear();
            host.ui_writes.clear();
            // A trapped guest may have changed its own memory or globals.
            self.faulted = true;
            return Err(guest_error("update Wasm plugin", error));
        }
        Ok(host)
    }
}

struct Host {
    limits: StoreLimits,
    capabilities: Capabilities,
    properties: Option<BTreeMap<String, PropertyValue>>,
    actors: Vec<Actor>,
    commands: Vec<Command>,
    scene_values: Option<BTreeMap<String, GameplayValue>>,
    catalog: Option<GameplayCatalog>,
    gameplay_writes: BTreeMap<String, GameplayValue>,
    input: Option<InputFrame>,
    ui_widgets: Option<UiWidgetStates>,
    ui_events: Vec<UiActivation>,
    ui_writes: UiWidgetPatches,
    updating: bool,
}

fn guest_error(action: &str, error: wasmtime::Error) -> anyhow::Error {
    anyhow!("{action}: {}", format!("{error:#}").escape_debug())
}

#[cfg(test)]
mod tests;
