use std::{collections::BTreeMap, sync::OnceLock};

use anyhow::{Context, Result, anyhow, ensure};
use wasmtime::{
    Config, Engine, InstancePre, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};
use zeph_asset::MAX_WASM_PLUGIN_BYTES;
use zeph_gameplay::script_properties::Instance as DeclaredProperties;
use zeph_gameplay::{
    GameplayCatalog, GameplayValue, OutlineStyle, UiActivation, UiWidgetPatches, UiWidgetStates,
    properties::{EntityProperties, ReferenceFrame},
};
use zeph_input::InputFrame;

mod catalog;
mod entity_properties;
mod entity_references;
mod gameplay;
mod imports;
mod input;
mod outline;
mod prefab_spawn;
mod properties;
mod runtime_entities;
mod trigger_events;
mod ui_widgets;
mod visual_pointer_events;
mod world_selection;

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
        let uses_outline = module
            .imports()
            .any(|import| import.module() == outline::NAMESPACE);
        if uses_outline {
            outline::link(&mut linker)?;
        }
        let mut entity_property_imports = module
            .imports()
            .filter(|import| import.module() == entity_properties::NAMESPACE)
            .peekable();
        let uses_entity_properties = entity_property_imports.peek().is_some();
        let may_write_entity_basis =
            entity_property_imports.any(|import| import.name() == entity_properties::WRITE_IMPORT);
        if uses_entity_properties {
            entity_properties::link(&mut linker)?;
        }
        let mut reference_imports = module
            .imports()
            .filter(|import| import.module() == entity_references::NAMESPACE)
            .peekable();
        let uses_entity_references = reference_imports.peek().is_some();
        let uses_native_component_fields =
            reference_imports.any(|import| entity_references::is_native_import(import.name()));
        if uses_entity_references {
            entity_references::link(&mut linker, uses_native_component_fields)?;
        }
        let mut runtime_imports = module
            .imports()
            .filter(|import| import.module() == runtime_entities::NAMESPACE)
            .peekable();
        let uses_runtime_entities = runtime_imports.peek().is_some();
        let uses_runtime_component_fields =
            runtime_imports.any(|import| runtime_entities::is_component_import(import.name()));
        if uses_runtime_entities {
            runtime_entities::link(&mut linker, uses_runtime_component_fields)?;
        }
        let uses_trigger_events = module
            .imports()
            .any(|import| import.module() == trigger_events::NAMESPACE);
        if uses_trigger_events {
            trigger_events::link(&mut linker)?;
        }
        let uses_visual_pointer_events = module
            .imports()
            .any(|import| import.module() == visual_pointer_events::NAMESPACE);
        if uses_visual_pointer_events {
            visual_pointer_events::link(&mut linker)?;
        }
        let uses_world_selection = module
            .imports()
            .any(|import| import.module() == world_selection::NAMESPACE);
        if uses_world_selection {
            world_selection::link(&mut linker)?;
        }
        let uses_prefab_spawn = module
            .imports()
            .any(|import| import.module() == prefab_spawn::NAMESPACE);
        if uses_prefab_spawn {
            prefab_spawn::link(&mut linker)?;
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
            uses_outline,
            uses_entity_properties,
            may_write_entity_basis,
            uses_entity_references,
            uses_native_component_fields,
            uses_runtime_entities: uses_runtime_entities
                || uses_trigger_events
                || uses_visual_pointer_events
                || uses_world_selection
                || uses_prefab_spawn,
            uses_runtime_component_fields,
            uses_trigger_events,
            uses_visual_pointer_events,
            uses_world_selection,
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
    uses_outline: bool,
    uses_entity_properties: bool,
    may_write_entity_basis: bool,
    uses_entity_references: bool,
    uses_native_component_fields: bool,
    uses_runtime_entities: bool,
    uses_runtime_component_fields: bool,
    uses_trigger_events: bool,
    uses_visual_pointer_events: bool,
    uses_world_selection: bool,
    uses_ui: bool,
    uses_ui_events: bool,
}

impl PluginModule {
    /// Bytes in the compiled image, excluding guest instances and host bookkeeping.
    pub fn compiled_image_bytes(&self) -> usize {
        let image = self.instance.module().image_range();
        image.end.addr() - image.start.addr()
    }

    pub fn uses_gameplay_catalog(&self) -> bool {
        self.uses_catalog
    }

    pub fn uses_action_input(&self) -> bool {
        self.uses_input
    }

    pub fn uses_trigger_events(&self) -> bool {
        self.uses_trigger_events
    }

    pub fn uses_visual_pointer_events(&self) -> bool {
        self.uses_visual_pointer_events
    }

    pub fn uses_world_selection(&self) -> bool {
        self.uses_world_selection
    }

    pub fn uses_runtime_component_fields(&self) -> bool {
        self.uses_runtime_component_fields
    }

    pub fn instantiate(&self, capabilities: Capabilities) -> Result<Plugin> {
        self.instantiate_with_properties(capabilities, None)
    }

    pub fn instantiate_with_properties(
        &self,
        capabilities: Capabilities,
        properties: Option<BTreeMap<String, PropertyValue>>,
    ) -> Result<Plugin> {
        self.instantiate_inner(capabilities, properties, None)
    }

    pub fn instantiate_with_declared_properties(
        &self,
        capabilities: Capabilities,
        declared: Option<DeclaredProperties>,
    ) -> Result<Plugin> {
        self.instantiate_inner(capabilities, None, declared)
    }

    fn instantiate_inner(
        &self,
        capabilities: Capabilities,
        properties: Option<BTreeMap<String, PropertyValue>>,
        declared: Option<DeclaredProperties>,
    ) -> Result<Plugin> {
        if let Some(properties) = &properties {
            properties::validate(properties)?;
        }
        let entity_references = self
            .uses_entity_references
            .then(|| ReferenceFrame::from_instance(declared.as_ref()));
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
                declared,
                actors: Vec::new(),
                commands: Vec::new(),
                scene_values: None,
                catalog: None,
                gameplay_writes: BTreeMap::new(),
                input: None,
                outline: None,
                entity_properties: None,
                entity_property_writes: entity_properties::Writes::default(),
                entity_references,
                native_reference_fields: Vec::new(),
                legacy_outline_written: false,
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
            uses_outline: self.uses_outline,
            uses_entity_properties: self.uses_entity_properties,
            may_write_entity_basis: self.may_write_entity_basis,
            uses_native_component_fields: self.uses_native_component_fields,
            uses_runtime_entities: self.uses_runtime_entities,
            uses_runtime_component_fields: self.uses_runtime_component_fields,
            uses_trigger_events: self.uses_trigger_events,
            uses_visual_pointer_events: self.uses_visual_pointer_events,
            uses_world_selection: self.uses_world_selection,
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
    uses_outline: bool,
    uses_entity_properties: bool,
    may_write_entity_basis: bool,
    uses_native_component_fields: bool,
    uses_runtime_entities: bool,
    uses_runtime_component_fields: bool,
    uses_trigger_events: bool,
    uses_visual_pointer_events: bool,
    uses_world_selection: bool,
    uses_ui: bool,
    uses_ui_events: bool,
    faulted: bool,
}

#[derive(Default)]
pub struct SceneStep<'a> {
    pub values: Option<&'a mut BTreeMap<String, GameplayValue>>,
    pub ui: Option<&'a mut UiWidgetStates>,
    pub events: &'a [UiActivation],
    pub input: Option<&'a mut InputFrame>,
    pub outline: Option<&'a mut OutlineStyle>,
    pub entity_properties: Option<&'a mut EntityProperties>,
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

    pub fn uses_outline(&self) -> bool {
        self.uses_outline
    }

    pub fn uses_entity_properties(&self) -> bool {
        self.uses_entity_properties
    }

    pub fn may_write_entity_basis(&self) -> bool {
        self.may_write_entity_basis
    }

    pub fn uses_entity_references(&self) -> bool {
        self.store.data().entity_references.is_some()
    }

    pub fn uses_native_component_fields(&self) -> bool {
        self.uses_native_component_fields
    }

    pub fn uses_runtime_entities(&self) -> bool {
        self.uses_runtime_entities
    }

    pub fn uses_runtime_component_fields(&self) -> bool {
        self.uses_runtime_component_fields
    }

    pub fn uses_trigger_events(&self) -> bool {
        self.uses_trigger_events
    }

    pub fn uses_visual_pointer_events(&self) -> bool {
        self.uses_visual_pointer_events
    }

    pub fn uses_world_selection(&self) -> bool {
        self.uses_world_selection
    }

    pub fn with_entity_references<R>(&mut self, f: impl FnOnce(&mut ReferenceFrame) -> R) -> R {
        match &mut self.store.data_mut().entity_references {
            Some(frame) => f(frame),
            None => f(&mut ReferenceFrame::default()),
        }
    }

    pub fn finish_declared_properties(&mut self, commit: bool) {
        let host = self.store.data_mut();
        if self.uses_entity_properties
            && let Some(properties) = &mut host.declared
        {
            properties.finish(commit);
        }
        if !commit && let Some(references) = &mut host.entity_references {
            references.discard();
        }
    }

    pub fn step(&mut self, tick: u64, actors: &[Actor]) -> Result<&[Command]> {
        Ok(&self
            .step_inner(tick, actors, SceneStep::default())?
            .commands)
    }

    pub fn step_with_gameplay(
        &mut self,
        tick: u64,
        actors: &[Actor],
        values: &mut BTreeMap<String, GameplayValue>,
    ) -> Result<(&[Command], BTreeMap<String, GameplayValue>)> {
        let scene = SceneStep {
            values: Some(values),
            ..Default::default()
        };
        let host = self.step_inner(tick, actors, scene)?;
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
        self.step_with_scene(
            tick,
            actors,
            SceneStep {
                values: Some(values),
                ui: Some(ui),
                events,
                input,
                outline: None,
                entity_properties: None,
            },
        )
    }

    pub fn step_with_scene(
        &mut self,
        tick: u64,
        actors: &[Actor],
        scene: SceneStep<'_>,
    ) -> Result<(&[Command], BTreeMap<String, GameplayValue>, UiWidgetPatches)> {
        let host = self.step_inner(tick, actors, scene)?;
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
        SceneStep {
            mut values,
            mut ui,
            events,
            mut input,
            outline,
            entity_properties,
        }: SceneStep<'_>,
    ) -> Result<&mut Host> {
        ensure!(!self.faulted, "Wasm plugin instance faulted");
        ensure!(actors.len() <= MAX_ACTORS, "too many Wasm plugin actors");
        ensure!(
            !self.uses_entity_properties || entity_properties.is_none() || actors.len() == 1,
            "Wasm entity properties need exactly one attached actor"
        );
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
        if self.uses_outline {
            host.outline = outline.as_deref().copied();
            host.legacy_outline_written = false;
        }
        if self.uses_entity_properties {
            host.entity_properties = entity_properties.as_deref().copied();
            host.entity_property_writes = entity_properties::Writes::default();
            if let Some(properties) = &mut host.declared {
                properties.finish(false);
            }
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
        let staged_outline = host.outline.take();
        let staged_entity_properties = host.entity_properties.take();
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
            if let Some(references) = &mut host.entity_references {
                references.discard();
            }
            if self.uses_entity_properties
                && let Some(properties) = &mut host.declared
            {
                properties.finish(false);
            }
            host.commands.clear();
            host.gameplay_writes.clear();
            host.ui_writes.clear();
            // A trapped guest may have changed its own memory or globals.
            self.faulted = true;
            return Err(guest_error("update Wasm plugin", error));
        }
        if let Some(style) = staged_outline {
            *outline.expect("outline was copied into the host") = style;
        }
        if let Some(properties) = staged_entity_properties {
            *entity_properties.expect("entity properties were copied into the host") = properties;
        }
        Ok(host)
    }
}

struct Host {
    limits: StoreLimits,
    capabilities: Capabilities,
    properties: Option<BTreeMap<String, PropertyValue>>,
    declared: Option<DeclaredProperties>,
    actors: Vec<Actor>,
    commands: Vec<Command>,
    scene_values: Option<BTreeMap<String, GameplayValue>>,
    catalog: Option<GameplayCatalog>,
    gameplay_writes: BTreeMap<String, GameplayValue>,
    input: Option<InputFrame>,
    outline: Option<OutlineStyle>,
    entity_properties: Option<EntityProperties>,
    entity_property_writes: entity_properties::Writes,
    entity_references: Option<ReferenceFrame>,
    native_reference_fields: Vec<(usize, usize)>,
    legacy_outline_written: bool,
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
