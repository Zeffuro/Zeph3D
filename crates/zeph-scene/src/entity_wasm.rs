use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, anyhow, ensure};
use glam::Vec3;
use zeph_ecs::World;
use zeph_gameplay::GameplayCatalog;
use zeph_gameplay::script_properties::Instance as DeclaredProperties;
use zeph_schedule::{SystemContext, SystemError};
use zeph_wasm::{
    Actor, Capabilities, Plugin, PluginEngine, PluginModule, PropertyValue, SceneStep,
};

use crate::{
    EntityId, MAX_ENTITY_SCRIPTS, Pose, Runtime,
    entity_references::ReferenceBindings,
    native_properties::NativeGroups,
    script_state::{ScriptFault, ScriptState},
};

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

    /// Bytes in the compiled image before any guest instances are created.
    pub fn compiled_image_bytes(&self) -> usize {
        self.0.compiled_image_bytes()
    }
}

pub struct SpawnedWasmRecipe {
    module: Arc<EntityWasmModule>,
    source: Option<Arc<str>>,
    declared: Option<DeclaredProperties>,
    needs_topology: bool,
}

impl SpawnedWasmRecipe {
    pub(super) fn uses_runtime_animation_properties(
        &self,
        rays: bool,
        triggers: bool,
        visual_pointer: bool,
        world_selection: bool,
        spawn: bool,
    ) -> bool {
        self.module.0.uses_runtime_component_fields()
            && (rays
                || (triggers && self.module.0.uses_trigger_events())
                || (visual_pointer && self.module.0.uses_visual_pointer_events())
                || (world_selection && self.module.0.uses_world_selection())
                || spawn)
    }

    pub fn new(
        module: Arc<EntityWasmModule>,
        declared: Option<DeclaredProperties>,
    ) -> Result<Self> {
        let mut plugin = module.0.instantiate_with_declared_properties(
            GRANTS,
            declared.as_ref().map(DeclaredProperties::fresh),
        )?;
        let needs_topology = plugin.uses_entity_properties()
            || plugin.with_entity_references(|frame| !frame.target_ids().is_empty());
        Ok(Self {
            module,
            source: None,
            declared,
            needs_topology,
        })
    }

    pub fn with_source(mut self, source: Arc<str>) -> Self {
        self.source = Some(source);
        self
    }

    pub(super) fn stage(
        &self,
        entity: EntityId,
        catalog: Option<&GameplayCatalog>,
        native: Option<(&NativeGroups, &World)>,
        mut resolve: impl FnMut(&str) -> Option<(EntityId, bool)>,
    ) -> Result<Attachment> {
        let declared = self.declared.as_ref().map(DeclaredProperties::fresh);
        let plugin = self
            .module
            .0
            .instantiate_with_declared_properties(GRANTS, declared)?;
        let mut attachment = Attachment::new(entity, plugin, catalog, self.source.clone(), true);
        let native = native.filter(|_| attachment.plugin.uses_native_component_fields());
        attachment.references = attachment.plugin.with_entity_references(|frame| {
            let bindings = ReferenceBindings::resolve(frame, native, &mut resolve)?;
            bindings.configure(frame);
            Ok::<_, anyhow::Error>(bindings)
        })?;
        Ok(attachment)
    }
}

/// Check the entity module's imports, start function and ABI exports.
pub fn validate_entity_wasm(bytes: &[u8]) -> Result<()> {
    EntityWasmModule::compile(bytes)?.0.instantiate(GRANTS)?;
    Ok(())
}

#[derive(Default)]
pub(super) struct EntityWasm {
    faults: BTreeMap<EntityId, Arc<ScriptFault>>,
    registered: bool,
    reads_action_input: bool,
    reads_catalog: bool,
    reads_triggers: bool,
    reads_visual_pointer: bool,
}

pub(super) struct Attachment {
    pub(super) entity: EntityId,
    pub(super) plugin: Plugin,
    pub(super) references: ReferenceBindings,
    fault: Arc<ScriptFault>,
    spawned: bool,
}

impl Attachment {
    fn new(
        entity: EntityId,
        mut plugin: Plugin,
        catalog: Option<&GameplayCatalog>,
        source: Option<Arc<str>>,
        spawned: bool,
    ) -> Self {
        plugin.set_gameplay_catalog(catalog);
        Self {
            entity,
            plugin,
            references: ReferenceBindings::default(),
            fault: Arc::new(ScriptFault {
                source,
                message: Default::default(),
            }),
            spawned,
        }
    }
}

impl EntityWasm {
    pub(super) fn install_spawned(
        &mut self,
        attachments: &mut Vec<Attachment>,
        attachment: Attachment,
    ) {
        debug_assert!(attachment.spawned);
        self.install(attachments, attachment);
    }

    fn install(&mut self, attachments: &mut Vec<Attachment>, attachment: Attachment) {
        self.faults
            .insert(attachment.entity, attachment.fault.clone());
        attachments.push(attachment);
    }

    pub(super) fn remove_spawned(
        &mut self,
        attachments: &mut Vec<Attachment>,
        entity: EntityId,
    ) -> Option<Arc<ScriptFault>> {
        let index = attachments
            .iter()
            .position(|attachment| attachment.spawned && attachment.entity == entity)?;
        attachments.remove(index);
        self.faults.remove(&entity)
    }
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
        self.attach_wasm_inner(entity, module, properties, None, None)
    }

    pub fn attach_wasm_with_declared_properties(
        &mut self,
        entity: EntityId,
        module: &EntityWasmModule,
        declared: Option<DeclaredProperties>,
    ) -> Result<()> {
        self.attach_wasm_inner(entity, module, None, declared, None)
    }

    pub fn attach_wasm_with_source(
        &mut self,
        entity: EntityId,
        module: &EntityWasmModule,
        declared: Option<DeclaredProperties>,
        source: Arc<str>,
    ) -> Result<()> {
        self.attach_wasm_inner(entity, module, None, declared, Some(source))
    }

    fn attach_wasm_inner(
        &mut self,
        entity: EntityId,
        module: &EntityWasmModule,
        properties: Option<BTreeMap<String, PropertyValue>>,
        declared: Option<DeclaredProperties>,
        source: Option<Arc<str>>,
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

        let plugin = if declared.is_some() {
            module
                .0
                .instantiate_with_declared_properties(GRANTS, declared)?
        } else {
            module.0.instantiate_with_properties(GRANTS, properties)?
        };
        self.register_wasm_system(module, plugin.uses_entity_properties());
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .expect("entity Wasm attachments");
        let attachment = Attachment::new(entity, plugin, state.catalog.as_ref(), source, false);
        self.entity_wasm.install(&mut state.wasm, attachment);
        state.prefab_spawns.reserve_authored_script(1);
        Ok(())
    }

    pub fn prepare_spawned_wasm(&mut self, recipe: &SpawnedWasmRecipe) -> Result<()> {
        ensure!(
            !self.fixed_started,
            "spawned Rust scripts must be prepared before the first fixed update"
        );
        self.register_wasm_system(&recipe.module, recipe.needs_topology);
        Ok(())
    }

    fn register_wasm_system(&mut self, module: &EntityWasmModule, needs_topology: bool) {
        if !self.entity_wasm.registered {
            self.ensure_script_state();
            let (access, native) = self.native_properties.script_access();
            self.add_fixed_system(
                "entity Wasm",
                access.write::<Pose>().write_resource::<ScriptState>(),
                move |context| step(context, &native),
            );
            self.entity_wasm.registered = true;
        }
        if needs_topology {
            self.property_topology.enable();
        }
        self.entity_wasm.reads_action_input |= module.0.uses_action_input();
        self.entity_wasm.reads_catalog |= module.0.uses_gameplay_catalog();
        self.entity_wasm.reads_triggers |= module.0.uses_trigger_events();
        self.entity_wasm.reads_visual_pointer |= module.0.uses_visual_pointer_events();
    }

    pub fn has_wasm_action_input(&self) -> bool {
        self.entity_wasm.reads_action_input
    }

    pub(super) fn has_wasm_trigger_reader(&self) -> bool {
        self.entity_wasm.reads_triggers
    }

    pub(super) fn has_wasm_visual_pointer_reader(&self) -> bool {
        self.entity_wasm.reads_visual_pointer
    }

    pub fn has_wasm_catalog_reader(&self) -> bool {
        self.entity_wasm.reads_catalog
    }

    pub fn wasm_fault(&self, entity: EntityId) -> Option<&str> {
        self.entity_wasm
            .faults
            .get(&entity)?
            .message
            .get()
            .map(String::as_str)
    }

    pub fn wasm_faults(&self) -> impl Iterator<Item = (EntityId, &str)> {
        self.wasm_fault_details().map(|(id, fault, _)| (id, fault))
    }

    pub fn wasm_fault_details(&self) -> impl Iterator<Item = (EntityId, &str, Option<&str>)> {
        self.entity_wasm
            .faults
            .iter()
            .filter_map(|(&entity, error)| {
                Some((
                    entity,
                    error.message.get()?.as_str(),
                    error.source.as_deref(),
                ))
            })
    }

    pub(super) fn has_attached_wasm(&self, entity: EntityId) -> bool {
        self.entity_wasm.faults.contains_key(&entity)
    }
}

fn step(
    context: &mut SystemContext<'_>,
    native: &crate::native_properties::NativeGroups,
) -> Result<(), SystemError> {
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
        animation,
        hierarchy,
        reference_updates,
        runtime_entities,
        trigger_events,
        visual_pointer_events,
        world_selection,
        prefab_spawns,
        ..
    } = &mut *state;
    let events = ui_events.at_tick(tick);
    let runtime_events = trigger_events.at_tick(tick);
    let pointer_events = visual_pointer_events
        .as_mut()
        .map(|events| events.at_tick(tick));
    let world_selection = world_selection
        .as_mut()
        .map(|selection| selection.at_tick(tick));
    let ray_source = crate::raycasts::has_source();
    reference_updates.begin(tick, &mut context.components);
    for attachment in wasm {
        let referenced = attachment.references.is_active();
        let trigger_source = runtime_events.filter(|_| attachment.plugin.uses_trigger_events());
        let pointer_source =
            pointer_events.filter(|_| attachment.plugin.uses_visual_pointer_events());
        let selection_source = world_selection.filter(|_| attachment.plugin.uses_world_selection());
        let entity_source = (ray_source
            || trigger_source.is_some()
            || pointer_source.is_some()
            || selection_source.is_some()
            || prefab_spawns.enabled_for(attachment.entity)
            || runtime_entities.has_handles(attachment.entity))
            && attachment.plugin.uses_runtime_entities();
        let mut pose = context.components.get_mut::<Pose>(attachment.entity)?;
        let uses_entity_properties = attachment.plugin.uses_entity_properties();
        if uses_entity_properties || referenced {
            pose.begin_script_property_tick();
        } else {
            pose.previous.translation = pose.current.translation;
        }
        if attachment.fault.message.get().is_some() {
            continue;
        }
        let actor = Actor {
            id: SELF_ACTOR,
            position: pose.current.translation.to_array(),
            movable: true,
        };
        let current_outline = if attachment.plugin.uses_outline()
            || uses_entity_properties
            || referenced
            || entity_source
        {
            outlines.get(attachment.entity)
        } else {
            None
        };
        let mut outline = current_outline;
        let mut properties =
            (uses_entity_properties || referenced).then(|| pose.script_properties(current_outline));
        let before =
            properties.or_else(|| entity_source.then(|| pose.script_properties(current_outline)));
        drop(pose);
        if referenced {
            attachment.plugin.with_entity_references(|frame| {
                attachment
                    .references
                    .sample(frame, &mut context.components, (outlines, animation))
            });
        }
        let spawn_checkpoint = prefab_spawns.checkpoint();
        match runtime_entities.run(
            entity_source.then_some(attachment.entity),
            &mut context.components,
            (outlines, animation, hierarchy, native),
            (trigger_source, pointer_source, selection_source),
            prefab_spawns,
            || {
                attachment.plugin.step_with_scene(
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
                )
            },
        ) {
            Ok((commands, writes, ui_writes)) => {
                let movement = commands.first().map(|command| command.position);
                let transaction = referenced || !runtime_entities.writes().is_empty();
                if transaction {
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
                            (frame, runtime_entities.writes(), native),
                            (attachment.entity, before, after),
                            hierarchy,
                            &mut context.components,
                            (outlines, animation),
                        )
                    });
                    if let Err(error) = result {
                        prefab_spawns.rollback(spawn_checkpoint);
                        attachment.plugin.finish_declared_properties(false);
                        let _ = attachment.fault.message.set(error.to_string());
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
                        prefab_spawns.rollback(spawn_checkpoint);
                        attachment.plugin.finish_declared_properties(false);
                        let _ = attachment.fault.message.set(error.to_string());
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
                if !transaction
                    && let Some(style) = outline.filter(|&style| Some(style) != current_outline)
                {
                    outlines.update(attachment.entity, style);
                }
                attachment.plugin.finish_declared_properties(true);
            }
            Err(error) => {
                prefab_spawns.rollback(spawn_checkpoint);
                let _ = attachment.fault.message.set(error.to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
