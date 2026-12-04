use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, ensure};
use glam::Vec3;
use zeph_physics::{
    BodyDesc3d, BodyHandle, BodyKind, CollisionLayers, PhysicsWorld3d, Shape3d, ShapeHandle,
};
use zeph_scene::EntityId;

use crate::{CollisionLayer, EntityScene, camera::ObstacleBox, character::TriggerConnection};

use super::{ScriptRayBindings, TriggerAreas};

#[cfg(any(feature = "luau", feature = "wasm"))]
use {super::RigidTriggerEvents, crate::character::TriggerConnections, std::collections::HashSet};

#[cfg(test)]
mod tests;

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) struct SpawnBoneTrigger3d {
    pub(crate) membership: u32,
    pub(crate) connections: Vec<TriggerConnection>,
}

#[derive(Default)]
pub(crate) struct BoneTriggers {
    bodies: BTreeMap<EntityId, BoneSensor>,
}

struct BoneSensor {
    body: BodyHandle,
    shape: ShapeHandle,
    pose: Option<ObstacleBox>,
    enabled: bool,
    sampled: bool,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    spawned: bool,
}

impl BoneTriggers {
    pub(crate) fn has_in(scene: &EntityScene) -> bool {
        scene
            .bone_triggers_3d()
            .any(|(_, trigger)| trigger.joint.is_some())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    pub(crate) fn insert(
        world: &mut PhysicsWorld3d,
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
        layers: &[CollisionLayer],
        areas: &mut TriggerAreas,
        rays: &mut ScriptRayBindings,
    ) -> Result<Self> {
        let mut triggers = Self::default();
        if !Self::has_in(scene) {
            return Ok(triggers);
        }
        let ids: HashMap<_, _> = ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
        for (name, trigger) in scene
            .bone_triggers_3d()
            .filter(|(_, trigger)| trigger.joint.is_some())
        {
            let id = *ids
                .get(name)
                .with_context(|| format!("missing Bone Trigger 3D entity {name:?}"))?;
            let membership = trigger.resolve_membership(layers)?;
            let sensor = BoneSensor::new(world, membership)
                .with_context(|| format!("insert Bone Trigger 3D {name:?}"))?;
            areas.insert_bone_trigger(sensor.body, name, id);
            if rays.enabled {
                rays.insert(sensor.body, id);
            }
            triggers.bodies.insert(id, sensor);
        }
        Ok(triggers)
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn register_spawned<'a>(
        &mut self,
        world: &mut PhysicsWorld3d,
        areas: &mut TriggerAreas,
        rays: &mut ScriptRayBindings,
        connections: &mut TriggerConnections,
        nodes: impl IntoIterator<Item = (EntityId, String, &'a SpawnBoneTrigger3d)>,
    ) -> Result<()> {
        let nodes: Vec<_> = nodes.into_iter().collect();
        let mut ids = HashSet::with_capacity(nodes.len());
        let mut names = HashSet::with_capacity(nodes.len());
        for (id, name, _) in &nodes {
            ensure!(
                ids.insert(*id)
                    && names.insert(name.as_str())
                    && !self.bodies.contains_key(id)
                    && !rays.by_entity.contains_key(id),
                "duplicate spawned Bone Trigger 3D on {name:?}"
            );
        }

        let mut added = Vec::with_capacity(nodes.len());
        for (id, name, trigger) in nodes {
            match BoneSensor::new(world, trigger.membership) {
                Ok(mut sensor) => {
                    sensor.spawned = true;
                    added.push((id, name, trigger, sensor));
                }
                Err(error) => {
                    for (_, _, _, sensor) in added {
                        world.remove_body(sensor.body).expect("new Bone Trigger 3D");
                    }
                    return Err(error).with_context(|| format!("insert Bone Trigger 3D {name:?}"));
                }
            }
        }
        for (id, name, trigger, sensor) in added {
            areas.insert_bone_trigger(sensor.body, &name, id);
            if rays.enabled {
                rays.insert(sensor.body, id);
            }
            connections.insert(name, &trigger.connections);
            self.bodies.insert(id, sensor);
        }
        Ok(())
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn retire_spawned(
        &mut self,
        world: &mut PhysicsWorld3d,
        areas: &mut TriggerAreas,
        rays: &mut ScriptRayBindings,
        connections: &mut TriggerConnections,
        rigid_triggers: &mut RigidTriggerEvents,
        nodes: &[EntityId],
    ) -> Result<()> {
        for &id in nodes {
            let Some(sensor) = self.bodies.get(&id).filter(|sensor| sensor.spawned) else {
                continue;
            };
            world.remove_body(sensor.body)?;
            let body = sensor.body;
            self.bodies.remove(&id);
            rays.remove(body, id);
            let (exit, entity) = areas.remove_bone_trigger(body);
            connections.retire(&exit.trigger);
            rigid_triggers.record_retired_bone(body, exit, entity);
        }
        Ok(())
    }

    pub(crate) fn sync(
        &mut self,
        world: &mut PhysicsWorld3d,
        poses: &[(EntityId, ObstacleBox)],
    ) -> Result<()> {
        for sensor in self.bodies.values_mut() {
            sensor.sampled = false;
        }
        for &(id, pose) in poses {
            let sensor = self
                .bodies
                .get_mut(&id)
                .context("unregistered Bone Trigger 3D")?;
            ensure!(!sensor.sampled, "Bone Trigger 3D was sampled twice");
            ensure!(
                pose.center.is_finite()
                    && pose.rotation.is_normalized()
                    && pose.half_extents.is_finite()
                    && pose.half_extents.min_element() > 0.0,
                "invalid Bone Trigger 3D pose"
            );
            sensor.sampled = true;
        }
        for (id, pose) in poses {
            self.bodies
                .get_mut(id)
                .expect("validated Bone Trigger 3D")
                .sync(world, *pose)?;
        }
        for sensor in self.bodies.values_mut() {
            if sensor.enabled && !sensor.sampled {
                world.set_shape_enabled(sensor.shape, false)?;
                sensor.enabled = false;
            }
        }
        Ok(())
    }
}

impl BoneSensor {
    fn new(world: &mut PhysicsWorld3d, membership: u32) -> Result<Self> {
        let body = world.insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            ..Default::default()
        })?;
        let inserted = world
            .insert_shape_with_sensor(
                body,
                Shape3d::Box {
                    half_extents: Vec3::ONE,
                },
                CollisionLayers::new(membership, u32::MAX),
                true,
            )
            .and_then(|shape| {
                world.set_shape_enabled(shape, false)?;
                Ok(shape)
            });
        let shape = match inserted {
            Ok(shape) => shape,
            Err(error) => {
                world.remove_body(body).expect("new Bone Trigger 3D body");
                return Err(error.into());
            }
        };
        Ok(Self {
            body,
            shape,
            pose: None,
            enabled: false,
            sampled: false,
            #[cfg(any(feature = "luau", feature = "wasm"))]
            spawned: false,
        })
    }

    fn sync(&mut self, world: &mut PhysicsWorld3d, pose: ObstacleBox) -> Result<()> {
        if self
            .pose
            .is_none_or(|last| last.half_extents != pose.half_extents)
        {
            world.set_shape_geometry(
                self.shape,
                Shape3d::Box {
                    half_extents: pose.half_extents,
                },
            )?;
        }
        if self
            .pose
            .is_none_or(|last| last.center != pose.center || last.rotation != pose.rotation)
        {
            world.set_body_pose(self.body, pose.center, pose.rotation)?;
        }
        if !self.enabled {
            world.set_shape_enabled(self.shape, true)?;
            self.enabled = true;
        }
        self.pose = Some(pose);
        Ok(())
    }
}

pub(crate) fn bone_trigger_connections(
    scene: &EntityScene,
) -> impl Iterator<Item = (&str, &[TriggerConnection])> {
    scene
        .bone_triggers_3d()
        .map(|(name, trigger)| (name, trigger.connections.as_slice()))
}
