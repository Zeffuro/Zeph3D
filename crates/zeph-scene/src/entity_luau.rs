use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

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
    script_state::ScriptState,
};

const SELF_ACTOR: u32 = 1;

type Fault = Arc<OnceLock<String>>;

#[derive(Default)]
pub(super) struct EntityLuau {
    faults: HashMap<EntityId, Fault>,
    uses_properties: bool,
}

pub(super) struct Attachment {
    entity: EntityId,
    speed: f32,
    pub(super) script: Script,
    pub(super) references: crate::entity_references::ReferenceBindings,
    fault: Fault,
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
        let grants = Capabilities {
            read_positions: true,
            move_actors: true,
        };
        let script = if declared.is_some() {
            Script::new_with_declared_properties(name, source, grants, declared)?
        } else {
            Script::new_with_properties(name, source, grants, properties)?
        };
        if self.entity_luau.faults.is_empty() {
            self.ensure_script_state();
            let access = self.native_properties.script_access();
            self.add_fixed_system(
                "entity Luau",
                access
                    .write::<Pose>()
                    .write_resource::<ScriptState>()
                    .write_resource::<Extraction>(),
                step,
            );
        }
        let fault = Fault::default();
        if script.uses_entity_properties() {
            self.property_topology.enable();
        }
        self.entity_luau.uses_properties |= script.uses_entity_properties();
        self.resources
            .get_mut::<ScriptState>()
            .expect("entity Luau attachments")
            .luau
            .push(Attachment {
                entity,
                speed,
                script,
                references: Default::default(),
                fault: fault.clone(),
            });
        self.entity_luau.faults.insert(entity, fault);
        Ok(())
    }

    /// The first fixed-update fault, which disables this attachment for the runtime's lifetime.
    pub fn luau_fault(&self, entity: EntityId) -> Option<&str> {
        self.entity_luau
            .faults
            .get(&entity)?
            .get()
            .map(String::as_str)
    }

    pub fn luau_faults(&self) -> impl Iterator<Item = (EntityId, &str)> {
        self.entity_luau
            .faults
            .iter()
            .filter_map(|(&entity, error)| Some((entity, error.get()?.as_str())))
    }

    pub(super) fn has_attached_luau(&self, entity: EntityId) -> bool {
        self.entity_luau.faults.contains_key(&entity)
    }

    pub fn has_luau_scripts(&self) -> bool {
        !self.entity_luau.faults.is_empty()
    }

    pub fn has_luau_gameplay(&self) -> bool {
        self.has_luau_scripts()
            && self.resources.get::<ScriptState>().is_some_and(|state| {
                self.entity_luau.uses_properties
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

fn step(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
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
        outlines,
        luau,
        ..
    } = &mut *state;
    let use_gameplay = !values.is_empty()
        || !widgets.states.is_empty()
        || ui_events.enabled
        || input.is_some()
        || catalog.is_some()
        || camera.is_some();
    let events = ui_events.at_tick(tick);
    reference_updates.begin(tick, &mut context.components);
    for attachment in luau {
        let referenced = attachment.references.is_active();
        let mut pose = context.components.get_mut::<Pose>(attachment.entity)?;
        if attachment.script.uses_entity_properties() || referenced {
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
        let outline = outlines.get(attachment.entity);
        let entity = (attachment.script.uses_entity_properties() || referenced)
            .then(|| pose.script_properties(outline));
        drop(pose);
        if referenced {
            attachment.script.with_entity_references(|frame| {
                attachment
                    .references
                    .sample(frame, &mut context.components, outlines)
            });
        }
        let result = if !use_gameplay && outline.is_none() && entity.is_none() {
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
        };
        match result {
            Ok((commands, writes)) => {
                let movement = commands.first().map(|command| command.position);
                if referenced {
                    let before = entity.expect("reference owner snapshot");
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
                            frame,
                            (attachment.entity, before, after),
                            hierarchy,
                            &mut context.components,
                            outlines,
                        )
                    });
                    if let Err(error) = result {
                        attachment.script.finish_declared_properties(false);
                        let _ = attachment.fault.set(error.to_string());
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
                        attachment.script.finish_declared_properties(false);
                        let _ = attachment.fault.set(error.to_string());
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
                if !referenced && let Some(style) = writes.outline {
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
                attachment.script.finish_declared_properties(false);
                let _ = attachment.fault.set(error.to_string());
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
