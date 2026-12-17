use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use glam::Vec3;
use zeph_gameplay::script_properties::Instance as DeclaredProperties;
use zeph_luau::{
    Actor, CameraInput, Capabilities, GameplayExtensions, GameplayInput, GameplayWrites, Script,
};
#[cfg(test)]
use zeph_schedule::Access;
use zeph_schedule::{SystemContext, SystemError};

use crate::{
    EntityId, Extraction, LuauPropertyValue, MAX_ENTITY_SCRIPTS, Pose, Runtime,
    script_state::{ScriptFault, ScriptState},
};

mod spawned;
pub use spawned::SpawnedLuauRecipe;

const SELF_ACTOR: u32 = 1;
const ENTITY_GRANTS: Capabilities = Capabilities {
    read_positions: true,
    move_actors: true,
};

#[derive(Default)]
pub(super) struct EntityLuau {
    faults: BTreeMap<EntityId, Arc<ScriptFault>>,
    property_users: usize,
    system_installed: bool,
    spawned_enabled: bool,
}

pub(super) struct Attachment {
    pub(super) entity: EntityId,
    speed: f32,
    pub(super) script: Script,
    pub(super) references: crate::entity_references::ReferenceBindings,
    fault: Arc<ScriptFault>,
    spawned: bool,
}

impl Attachment {
    fn new(entity: EntityId, speed: f32, script: Script, source: Arc<str>, spawned: bool) -> Self {
        Self {
            entity,
            speed,
            script,
            references: Default::default(),
            fault: Arc::new(ScriptFault {
                source: Some(source),
                message: Default::default(),
            }),
            spawned,
        }
    }
}

impl EntityLuau {
    fn install(&mut self, attachments: &mut Vec<Attachment>, attachment: Attachment) {
        let previous = self
            .faults
            .insert(attachment.entity, attachment.fault.clone());
        debug_assert!(previous.is_none());
        self.property_users += usize::from(attachment.script.uses_entity_properties());
        attachments.push(attachment);
    }
}

impl Runtime {
    /// Attach a fresh VM before fixed updates. Actor 1 is the entity's local translation.
    pub fn attach_luau(
        &mut self,
        entity: EntityId,
        name: &str,
        source: &str,
        speed: f32,
    ) -> Result<()> {
        self.attach_luau_with_properties(entity, name, source, speed, None)
    }

    /// Attach a fresh VM with the optional named values for its fixed-update callback.
    pub fn attach_luau_with_properties(
        &mut self,
        entity: EntityId,
        name: &str,
        source: &str,
        speed: f32,
        properties: Option<&[(String, LuauPropertyValue)]>,
    ) -> Result<()> {
        self.attach_luau_inner(entity, name, source, speed, properties, None)
    }

    pub fn attach_luau_with_declared_properties(
        &mut self,
        entity: EntityId,
        name: &str,
        source: &str,
        speed: f32,
        declared: Option<DeclaredProperties>,
    ) -> Result<()> {
        self.attach_luau_inner(entity, name, source, speed, None, declared)
    }

    fn attach_luau_inner(
        &mut self,
        entity: EntityId,
        name: &str,
        source: &str,
        speed: f32,
        properties: Option<&[(String, LuauPropertyValue)]>,
        declared: Option<DeclaredProperties>,
    ) -> Result<()> {
        ensure!(
            !self.fixed_started,
            "Luau scripts must be attached before the first fixed update"
        );
        self.world
            .get::<Pose>(entity)
            .context("Luau attachment needs a live scene entity")?;
        ensure!(
            !self.has_attached_luau(entity),
            "entity already has a Luau attachment"
        );
        ensure!(
            self.entity_luau.faults.len() < MAX_ENTITY_SCRIPTS,
            "scene supports at most {MAX_ENTITY_SCRIPTS} Luau attachments"
        );
        ensure!(
            !self.is_gameplay_actor(entity)
                && !self.is_scripted_actor(entity)
                && !self.is_plugin_actor(entity)
                && !self.is_physics_actor(entity),
            "entity already has a translation driver"
        );
        #[cfg(feature = "wasm")]
        ensure!(
            !self.has_attached_wasm(entity),
            "entity already has a Rust Script attachment"
        );
        ensure!(speed.is_finite(), "Luau speed must be finite");
        let script = if declared.is_some() {
            Script::new_with_declared_properties(name, source, ENTITY_GRANTS, declared)?
        } else {
            Script::new_with_properties(name, source, ENTITY_GRANTS, properties)?
        };
        self.install_luau_system();
        if script.uses_entity_properties() {
            self.property_topology.enable();
        }
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .expect("entity Luau attachments");
        self.entity_luau.install(
            &mut state.luau,
            Attachment::new(entity, speed, script, Arc::from(name), false),
        );
        state.prefab_spawns.reserve_authored_script(0);
        Ok(())
    }

    fn install_luau_system(&mut self) {
        if !self.entity_luau.system_installed {
            self.ensure_script_state();
            let (access, native) = self.native_properties.script_access();
            self.add_fixed_system(
                "entity Luau",
                access
                    .write::<Pose>()
                    .write_resource::<ScriptState>()
                    .write_resource::<Extraction>(),
                move |context| step(context, &native),
            );
            self.entity_luau.system_installed = true;
        }
    }

    /// The first fixed-update fault, which disables the attachment until removal.
    pub fn luau_fault(&self, entity: EntityId) -> Option<&str> {
        self.entity_luau
            .faults
            .get(&entity)?
            .message
            .get()
            .map(String::as_str)
    }

    pub fn luau_faults(&self) -> impl Iterator<Item = (EntityId, &str)> {
        self.luau_fault_details().map(|(id, fault, _)| (id, fault))
    }

    pub fn luau_fault_details(&self) -> impl Iterator<Item = (EntityId, &str, Option<&str>)> {
        self.entity_luau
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

    pub(super) fn has_attached_luau(&self, entity: EntityId) -> bool {
        self.entity_luau.faults.contains_key(&entity)
    }

    pub fn has_luau_scripts(&self) -> bool {
        self.entity_luau.supports_spawned() || !self.entity_luau.faults.is_empty()
    }

    pub fn has_luau_gameplay(&self) -> bool {
        self.has_luau_scripts()
            && self.resources.get::<ScriptState>().is_some_and(|state| {
                self.entity_luau.property_users != 0
                    || state.trigger_events.enabled
                    || state.visual_pointer_events.is_some()
                    || state.world_selection.is_some()
                    || !state.values.is_empty()
                    || !state.widgets.states.is_empty()
                    || state.ui_events.enabled
                    || state.input.is_some()
                    || state.catalog.is_some()
                    || state.camera.is_some()
                    || self
                        .entity_luau
                        .faults
                        .keys()
                        .any(|id| state.outlines.get(*id).is_some())
            })
    }
}

fn step(
    context: &mut SystemContext<'_>,
    native: &crate::native_properties::NativeGroups,
) -> Result<(), SystemError> {
    let tick = context.time().tick;
    let mut visibility = Vec::new();
    let mut state = context.resources.get_mut::<ScriptState>()?;
    state.begin_input_tick(tick);
    let ScriptState {
        values,
        widgets,
        triggers,
        ui_events,
        input,
        catalog,
        camera,
        hierarchy,
        reference_updates,
        runtime_entities,
        trigger_events,
        visual_pointer_events,
        world_selection,
        prefab_spawns,
        outlines,
        animation,
        luau,
        ..
    } = &mut *state;
    let runtime_events = trigger_events.at_tick(tick);
    let pointer_events = visual_pointer_events
        .as_mut()
        .map(|events| events.at_tick(tick));
    let world_selection = world_selection
        .as_mut()
        .map(|selection| selection.at_tick(tick));
    let use_gameplay = runtime_events.is_some()
        || pointer_events.is_some()
        || world_selection.is_some()
        || !values.is_empty()
        || !widgets.states.is_empty()
        || ui_events.enabled
        || input.is_some()
        || catalog.is_some()
        || camera.is_some();
    let events = ui_events.at_tick(tick);
    let queries_available = runtime_events.is_some()
        || pointer_events.is_some()
        || world_selection.is_some()
        || crate::raycasts::has_source();
    reference_updates.begin(tick, &mut context.components);
    for attachment in luau {
        let entity_source = queries_available
            || prefab_spawns.enabled_for(attachment.entity)
            || runtime_entities.has_handles(attachment.entity);
        let referenced = attachment.references.is_active();
        let mut pose = context.components.get_mut::<Pose>(attachment.entity)?;
        if attachment.script.uses_entity_properties() || referenced {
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
        let outline = outlines.get(attachment.entity);
        let entity = (attachment.script.uses_entity_properties() || referenced)
            .then(|| pose.script_properties(outline));
        let before = entity.or_else(|| entity_source.then(|| pose.script_properties(outline)));
        drop(pose);
        if referenced {
            attachment.script.with_entity_references(|frame| {
                attachment
                    .references
                    .sample(frame, &mut context.components, (outlines, animation))
            });
        }
        let spawn_checkpoint = prefab_spawns.checkpoint();
        let result = runtime_entities.run(
            entity_source.then_some(attachment.entity),
            &mut context.components,
            (outlines, animation, hierarchy, native),
            (runtime_events, pointer_events, world_selection),
            prefab_spawns,
            || {
                if !use_gameplay && outline.is_none() && entity.is_none() {
                    attachment
                        .script
                        .step_with_speed(tick, &[actor], attachment.speed)
                        .map(|moves| (moves, GameplayWrites::default()))
                } else {
                    let has_target = |name: &str| {
                        camera
                            .as_ref()
                            .is_some_and(|camera| camera.targets.contains_key(name))
                    };
                    attachment.script.step_with_gameplay_extensions(
                        tick,
                        &[actor],
                        attachment.speed,
                        GameplayInput {
                            triggers,
                            values,
                            ui: &widgets.states,
                            ui_events: events,
                            actions: input.as_ref(),
                        },
                        GameplayExtensions {
                            entity,
                            outline,
                            catalog: catalog.as_ref(),
                            camera: camera.as_ref().map(|camera| CameraInput {
                                views: &camera.views,
                                has_target: &has_target,
                                active: camera.active,
                                scripted: camera.scripted,
                                can_request: camera.accepts_requests && camera.pending.is_none(),
                            }),
                        },
                    )
                }
            },
        );
        match result {
            Ok((commands, writes)) => {
                let movement = commands.first().map(|command| command.position);
                let transaction = referenced || !runtime_entities.writes().is_empty();
                if transaction {
                    let before = before.expect("reference owner snapshot");
                    let mut after = writes.entity.unwrap_or(before);
                    if let Some(position) = movement {
                        after.translation = position;
                    }
                    if let Some(style) = writes.outline {
                        after.outline = Some(style);
                    }
                    let result = attachment.script.with_entity_references(|frame| {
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
                        attachment.script.finish_declared_properties(false);
                        let _ = attachment.fault.message.set(error.to_string());
                        continue;
                    }
                } else if let (Some(before), Some(after)) = (entity, writes.entity) {
                    if let Err(error) = hierarchy.apply(
                        &mut context.components,
                        attachment.entity,
                        &before,
                        &after,
                        movement,
                    ) {
                        prefab_spawns.rollback(spawn_checkpoint);
                        attachment.script.finish_declared_properties(false);
                        let _ = attachment.fault.message.set(error.to_string());
                        continue;
                    }
                    if after.outline != before.outline
                        && let Some(style) = after.outline
                    {
                        outlines.update(attachment.entity, style);
                    }
                } else if let Some(position) = movement {
                    context
                        .components
                        .get_mut::<Pose>(attachment.entity)?
                        .current
                        .translation = Vec3::from_array(position);
                }
                if !transaction && let Some(style) = writes.outline {
                    outlines.update(attachment.entity, style);
                }
                if let Some(visible) = writes.visible {
                    visibility.push((attachment.entity, visible));
                }
                for (name, value) in writes.values {
                    *values.get_mut(&name).expect("validated gameplay variable") = value;
                }
                widgets.apply(writes.ui);
                if let Some(command) = writes.camera {
                    camera
                        .as_mut()
                        .expect("validated camera grant")
                        .capture(command);
                }
                attachment.script.finish_declared_properties(true);
            }
            Err(error) => {
                prefab_spawns.rollback(spawn_checkpoint);
                attachment.script.finish_declared_properties(false);
                let _ = attachment.fault.message.set(error.to_string());
            }
        }
    }
    triggers.clear();
    drop(state);
    if !visibility.is_empty() {
        let mut extraction = context.resources.get_mut::<Extraction>()?;
        for (entity, visible) in visibility {
            extraction
                .set_subtree_visible(entity, visible)
                .map_err(|error| SystemError::Execution(error.into_boxed_dyn_error()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
