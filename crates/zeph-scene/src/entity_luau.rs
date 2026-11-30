use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, ensure};
use glam::Vec3;
use zeph_luau::{
    Actor, CameraInput, Capabilities, GameplayExtensions, GameplayInput, GameplayWrites, Script,
};
use zeph_schedule::{Access, SystemContext, SystemError};

use crate::{
    EntityId, Extraction, LuauPropertyValue, MAX_ENTITY_SCRIPTS, Pose, Runtime,
    script_state::ScriptState,
};

const SELF_ACTOR: u32 = 1;

type Fault = Arc<OnceLock<String>>;

#[derive(Default)]
pub(super) struct EntityLuau {
    faults: HashMap<EntityId, Fault>,
}

pub(super) struct Attachment {
    entity: EntityId,
    speed: f32,
    script: Script,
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
        let script = Script::new_with_properties(
            name,
            source,
            Capabilities {
                read_positions: true,
                move_actors: true,
            },
            properties,
        )?;
        if self.entity_luau.faults.is_empty() {
            self.ensure_script_state();
            self.add_fixed_system(
                "entity Luau",
                Access::new()
                    .write::<Pose>()
                    .write_resource::<ScriptState>()
                    .write_resource::<Extraction>(),
                step,
            );
        }
        let fault = Fault::default();
        self.resources
            .get_mut::<ScriptState>()
            .expect("entity Luau attachments")
            .luau
            .push(Attachment {
                entity,
                speed,
                script,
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
                !state.values.is_empty()
                    || !state.widgets.states.is_empty()
                    || state.ui_events.enabled
                    || state.input.is_some()
                    || state.catalog.is_some()
                    || state.camera.is_some()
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
    for attachment in luau {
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
        let result = if !use_gameplay {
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
                if let Some(visible) = writes.visible {
                    visibility.push((attachment.entity, visible));
                }
                if let Some(command) = commands.first() {
                    pose.current.translation = Vec3::from_array(command.position);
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
            }
            Err(error) => {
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
