use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, anyhow, ensure};
use glam::Vec3;
use zeph_schedule::{Access, SystemContext, SystemError};
use zeph_wasm::{Actor, Capabilities, Plugin, PluginEngine, PluginModule, PropertyValue};

use crate::script_state::ScriptState;
use crate::{EntityId, MAX_ENTITY_SCRIPTS, Pose, Runtime};

const SELF_ACTOR: u32 = 1;
const GRANTS: Capabilities = Capabilities {
    read_positions: true,
    move_actors: true,
};

pub struct EntityWasmModule(PluginModule);

impl EntityWasmModule {
    pub fn compile(bytes: &[u8]) -> Result<Self> {
        static ENGINE: OnceLock<Result<PluginEngine>> = OnceLock::new();
        let engine = ENGINE
            .get_or_init(PluginEngine::new)
            .as_ref()
            .map_err(|error| anyhow!("create Wasm plugin engine: {error:#}"))?;
        Ok(Self(engine.compile(bytes)?))
    }
}

/// Check the entity module's imports, start function and ABI exports.
pub fn validate_entity_wasm(bytes: &[u8]) -> Result<()> {
    EntityWasmModule::compile(bytes)?.0.instantiate(GRANTS)?;
    Ok(())
}

type Fault = Arc<OnceLock<String>>;

#[derive(Default)]
pub(super) struct EntityWasm {
    faults: HashMap<EntityId, Fault>,
    reads_action_input: bool,
    reads_catalog: bool,
}

pub(super) struct Attachment {
    entity: EntityId,
    pub(super) plugin: Plugin,
    fault: Fault,
}

impl Runtime {
    /// Attach an isolated guest before fixed updates. Actor 1 is its entity's local translation.
    pub fn attach_wasm(&mut self, entity: EntityId, module: &EntityWasmModule) -> Result<()> {
        self.attach_wasm_with_properties(entity, module, None)
    }

    pub fn attach_wasm_with_properties(
        &mut self,
        entity: EntityId,
        module: &EntityWasmModule,
        properties: Option<BTreeMap<String, PropertyValue>>,
    ) -> Result<()> {
        ensure!(
            !self.fixed_started,
            "Rust scripts must be attached before the first fixed update"
        );
        self.world
            .get::<Pose>(entity)
            .context("Rust Script attachment needs a live scene entity")?;
        ensure!(
            !self.has_attached_wasm(entity),
            "entity already has a Rust Script attachment"
        );
        ensure!(
            self.entity_wasm.faults.len() < MAX_ENTITY_SCRIPTS,
            "scene supports at most {MAX_ENTITY_SCRIPTS} Rust Script attachments"
        );
        ensure!(
            !self.is_gameplay_actor(entity)
                && !self.is_scripted_actor(entity)
                && !self.is_plugin_actor(entity)
                && !self.is_physics_actor(entity),
            "entity already has a translation driver"
        );
        #[cfg(feature = "luau")]
        ensure!(
            !self.has_attached_luau(entity),
            "entity already has a Luau attachment"
        );

        let mut plugin = module.0.instantiate_with_properties(GRANTS, properties)?;
        if self.entity_wasm.faults.is_empty() {
            self.ensure_script_state();
            self.add_fixed_system(
                "entity Wasm",
                Access::new()
                    .write::<Pose>()
                    .write_resource::<ScriptState>(),
                step,
            );
        }
        let fault = Fault::default();
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .expect("entity Wasm attachments");
        plugin.set_gameplay_catalog(state.catalog.as_ref());
        state.wasm.push(Attachment {
            entity,
            plugin,
            fault: fault.clone(),
        });
        self.entity_wasm.faults.insert(entity, fault);
        self.entity_wasm.reads_action_input |= module.0.uses_action_input();
        self.entity_wasm.reads_catalog |= module.0.uses_gameplay_catalog();
        Ok(())
    }

    pub fn has_wasm_action_input(&self) -> bool {
        self.entity_wasm.reads_action_input
    }

    pub fn has_wasm_catalog_reader(&self) -> bool {
        self.entity_wasm.reads_catalog
    }

    pub fn wasm_fault(&self, entity: EntityId) -> Option<&str> {
        self.entity_wasm
            .faults
            .get(&entity)?
            .get()
            .map(String::as_str)
    }

    pub fn wasm_faults(&self) -> impl Iterator<Item = (EntityId, &str)> {
        self.entity_wasm
            .faults
            .iter()
            .filter_map(|(&entity, error)| Some((entity, error.get()?.as_str())))
    }

    pub(super) fn has_attached_wasm(&self, entity: EntityId) -> bool {
        self.entity_wasm.faults.contains_key(&entity)
    }
}

fn step(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let tick = context.time().tick;
    let mut state = context.resources.get_mut::<ScriptState>()?;
    state.begin_input_tick(tick);
    let ScriptState {
        values,
        wasm,
        widgets,
        ui_events,
        input,
        ..
    } = &mut *state;
    let events = ui_events.at_tick(tick);
    for attachment in wasm {
        let mut pose = context.components.get_mut::<Pose>(attachment.entity)?;
        pose.previous.translation = pose.current.translation;
        if attachment.fault.get().is_some() {
            continue;
        }
        let actor = Actor {
            id: SELF_ACTOR,
            position: pose.current.translation.to_array(),
            movable: true,
        };
        match attachment.plugin.step_with_scene_input(
            tick,
            &[actor],
            values,
            &mut widgets.states,
            events,
            input.as_mut(),
        ) {
            Ok((commands, writes, ui_writes)) => {
                if let Some(command) = commands.first() {
                    pose.current.translation = Vec3::from_array(command.position);
                }
                for (name, value) in writes {
                    *values.get_mut(&name).expect("validated gameplay variable") = value;
                }
                widgets.apply(ui_writes);
            }
            Err(error) => {
                let _ = attachment.fault.set(error.to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
