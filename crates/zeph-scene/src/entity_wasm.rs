use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, anyhow, ensure};
use glam::Vec3;
use zeph_gameplay::script_properties::Instance as DeclaredProperties;
use zeph_schedule::{SystemContext, SystemError};
use zeph_wasm::{
    Actor, Capabilities, Plugin, PluginEngine, PluginModule, PropertyValue, SceneStep,
};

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
    pub(super) references: crate::entity_references::ReferenceBindings,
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
        self.attach_wasm_inner(entity, module, properties, None)
    }

    pub fn attach_wasm_with_declared_properties(
        &mut self,
        entity: EntityId,
        module: &EntityWasmModule,
        declared: Option<DeclaredProperties>,
    ) -> Result<()> {
        self.attach_wasm_inner(entity, module, None, declared)
    }

    fn attach_wasm_inner(
        &mut self,
        entity: EntityId,
        module: &EntityWasmModule,
        properties: Option<BTreeMap<String, PropertyValue>>,
        declared: Option<DeclaredProperties>,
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

        let mut plugin = if declared.is_some() {
            module
                .0
                .instantiate_with_declared_properties(GRANTS, declared)?
        } else {
            module.0.instantiate_with_properties(GRANTS, properties)?
        };
        if self.entity_wasm.faults.is_empty() {
            self.ensure_script_state();
            let access = self.native_properties.script_access();
            self.add_fixed_system(
                "entity Wasm",
                access.write::<Pose>().write_resource::<ScriptState>(),
                step,
            );
        }
        let fault = Fault::default();
        if plugin.uses_entity_properties() {
            self.property_topology.enable();
        }
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .expect("entity Wasm attachments");
        plugin.set_gameplay_catalog(state.catalog.as_ref());
        state.wasm.push(Attachment {
            entity,
            plugin,
            references: Default::default(),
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
        outlines,
        hierarchy,
        reference_updates,
        ..
    } = &mut *state;
    let events = ui_events.at_tick(tick);
    reference_updates.begin(tick, &mut context.components);
    for attachment in wasm {
        let referenced = attachment.references.is_active();
        let mut pose = context.components.get_mut::<Pose>(attachment.entity)?;
        let uses_entity_properties = attachment.plugin.uses_entity_properties();
        if uses_entity_properties || referenced {
            pose.begin_script_property_tick();
        } else {
            pose.previous.translation = pose.current.translation;
        }
        if attachment.fault.get().is_some() {
            continue;
        }
        let actor = Actor {
            id: SELF_ACTOR,
            position: pose.current.translation.to_array(),
            movable: true,
        };
        let current_outline =
            if attachment.plugin.uses_outline() || uses_entity_properties || referenced {
                outlines.get(attachment.entity)
            } else {
                None
            };
        let mut outline = current_outline;
        let before =
            (uses_entity_properties || referenced).then(|| pose.script_properties(current_outline));
        drop(pose);
        if referenced {
            attachment.plugin.with_entity_references(|frame| {
                attachment
                    .references
                    .sample(frame, &mut context.components, outlines)
            });
        }
        let mut properties = before;
        match attachment.plugin.step_with_scene(
            tick,
            &[actor],
            SceneStep {
                values: Some(values),
                ui: Some(&mut widgets.states),
                events,
                input: input.as_mut(),
                outline: outline.as_mut(),
                entity_properties: properties.as_mut(),
            },
        ) {
            Ok((commands, writes, ui_writes)) => {
                let movement = commands.first().map(|command| command.position);
                if referenced {
                    let before = before.expect("reference owner snapshot");
                    let mut after = properties.unwrap_or(before);
                    if let Some(position) = movement {
                        after.translation = position;
                    }
                    if outline != current_outline {
                        after.outline = outline;
                    }
                    let result = attachment.plugin.with_entity_references(|frame| {
                        reference_updates.commit(
                            &attachment.references,
                            frame,
                            (attachment.entity, before, after),
                            hierarchy,
                            &mut context.components,
                            outlines,
                        )
                    });
                    if let Err(error) = result {
                        attachment.plugin.finish_declared_properties(false);
                        let _ = attachment.fault.set(error.to_string());
                        continue;
                    }
                } else if let Some((before, after)) = before.zip(properties) {
                    if let Err(error) = hierarchy.apply(
                        &mut context.components,
                        attachment.entity,
                        &before,
                        &after,
                        movement,
                    ) {
                        attachment.plugin.finish_declared_properties(false);
                        let _ = attachment.fault.set(error.to_string());
                        continue;
                    }
                    if outline == current_outline {
                        outline = after.outline;
                    }
                } else if let Some(position) = movement {
                    context
                        .components
                        .get_mut::<Pose>(attachment.entity)?
                        .current
                        .translation = Vec3::from_array(position);
                }
                for (name, value) in writes {
                    *values.get_mut(&name).expect("validated gameplay variable") = value;
                }
                widgets.apply(ui_writes);
                if !referenced
                    && let Some(style) = outline.filter(|&style| Some(style) != current_outline)
                {
                    outlines.update(attachment.entity, style);
                }
                attachment.plugin.finish_declared_properties(true);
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
