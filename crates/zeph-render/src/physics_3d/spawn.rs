use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Quat, Vec3};
use zeph_physics::PhysicsWorld3d;
use zeph_scene::{EntityId, LocalTransform};

use super::{
    Body, RigidBodies3d, RigidTriggerEvents, ScriptRayBindings, SpawnBoneTrigger3d,
    StandalonePhysics3d, insert_dynamic_box, rigid_body_parent_basis,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(crate) struct SpawnRigidBody3d {
    position: Vec3,
    rotation: Quat,
    half_extents: Vec3,
    gravity_scale: f32,
    inverse_parent: Option<Mat4>,
    inverse_parent_basis: Mat3,
    reflection: Mat3,
}

impl SpawnRigidBody3d {
    /// Parent transforms are relative to the spawn origin.
    pub(crate) fn new(
        local: LocalTransform,
        parent: Option<Mat4>,
        gravity_scale: f32,
    ) -> Result<Self> {
        let basis = rigid_body_parent_basis(parent.unwrap_or(Mat4::IDENTITY))?;
        let parent_scale = parent.map_or(1.0, |parent| parent.x_axis.truncate().length());
        let half_extents = local.scale.abs() * parent_scale;
        let position = parent.map_or(Vec3::ZERO, |parent| {
            parent.transform_point3(local.translation)
        });
        let inverse_parent = parent.map(|parent| parent.inverse());
        ensure!(
            half_extents.is_finite()
                && half_extents.min_element() > 0.0
                && local.rotation.is_normalized()
                && position.is_finite()
                && inverse_parent.is_none_or(|parent| parent.is_finite())
                && gravity_scale.is_finite(),
            "invalid spawned Rigid Body 3D transform or gravity"
        );
        let reflection = Mat3::from_diagonal(Vec3::new(basis.determinant().signum(), 1.0, 1.0));
        let rotation = basis * Mat3::from_quat(local.rotation) * reflection;
        Ok(Self {
            position,
            rotation: Quat::from_mat3(&rotation).normalize(),
            half_extents,
            gravity_scale,
            inverse_parent,
            inverse_parent_basis: basis.transpose(),
            reflection,
        })
    }

    fn insert(
        self,
        world: &mut PhysicsWorld3d,
        id: EntityId,
        name: String,
        origin: Vec3,
    ) -> Result<Body> {
        let local_from_world = self.inverse_parent.map_or(Mat4::IDENTITY, |parent| {
            parent * Mat4::from_translation(-origin)
        });
        ensure!(
            local_from_world.is_finite(),
            "invalid placement of spawned Rigid Body 3D on {name:?}"
        );
        let handle = insert_dynamic_box(
            world,
            &name,
            origin + self.position,
            self.rotation,
            self.half_extents,
            self.gravity_scale,
        )?;
        Ok(Body {
            id,
            name,
            handle,
            local_from_world,
            inverse_parent_basis: self.inverse_parent_basis,
            reflection: self.reflection,
        })
    }
}

impl RigidBodies3d {
    pub(crate) fn register_spawned(
        bodies: &mut Option<Self>,
        world: &mut PhysicsWorld3d,
        rays: &mut ScriptRayBindings,
        origin: Vec3,
        nodes: impl IntoIterator<Item = (EntityId, String, SpawnRigidBody3d)>,
    ) -> Result<()> {
        let nodes: Vec<_> = nodes.into_iter().collect();
        if nodes.is_empty() {
            return Ok(());
        }
        let mut ids = HashSet::with_capacity(nodes.len());
        let mut names = HashSet::with_capacity(nodes.len());
        for (id, name, _) in &nodes {
            ensure!(
                ids.insert(*id) && names.insert(name.as_str()) && !rays.by_entity.contains_key(id),
                "duplicate spawned Rigid Body 3D on {name:?}"
            );
        }
        ensure!(
            bodies.as_ref().is_none_or(|bodies| {
                bodies
                    .bodies
                    .iter()
                    .all(|body| !ids.contains(&body.id) && !names.contains(body.name.as_str()))
            }),
            "spawned Rigid Body 3D conflicts with a live body"
        );
        let mut added: Vec<Body> = Vec::with_capacity(nodes.len());
        for (id, name, placement) in nodes {
            match placement.insert(world, id, name, origin) {
                Ok(body) => added.push(body),
                Err(error) => {
                    for body in added {
                        world.remove_body(body.handle).expect("new Rigid Body 3D");
                    }
                    return Err(error);
                }
            }
        }
        let bodies = bodies.get_or_insert_default();
        for body in &added {
            bodies.spawned.insert(body.id, body.handle);
            if rays.enabled {
                rays.insert(body.handle, body.id);
            }
        }
        bodies.bodies.extend(added);
        bodies.bodies.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        bodies.refresh_handles();
        Ok(())
    }

    pub(crate) fn retire_spawned(
        bodies: &mut Option<Self>,
        world: &mut PhysicsWorld3d,
        rays: &mut ScriptRayBindings,
        triggers: &mut RigidTriggerEvents,
        nodes: &[EntityId],
    ) -> Result<()> {
        let Some(active) = bodies else {
            return Ok(());
        };
        for node in nodes {
            if let Some(&handle) = active.spawned.get(node) {
                world
                    .body_state(handle)
                    .context("missing spawned Rigid Body 3D")?;
            }
        }
        let mut removed = false;
        for node in nodes {
            if let Some(&handle) = active.spawned.get(node) {
                world.remove_body(handle)?;
                active.spawned.remove(node);
                rays.remove(handle, *node);
                // Rapier's queued stop event still needs this participant.
                triggers.retired.insert(handle, *node);
                removed = true;
            }
        }
        if removed {
            active
                .bodies
                .retain(|body| !triggers.retired.contains_key(&body.handle));
            active.refresh_handles();
            if active.bodies.is_empty() {
                *bodies = None;
            }
        }
        Ok(())
    }
}

impl StandalonePhysics3d {
    pub(crate) fn register_spawned_bone_triggers<'a>(
        &mut self,
        nodes: impl IntoIterator<Item = (EntityId, String, &'a SpawnBoneTrigger3d)>,
    ) -> Result<()> {
        self.bone_triggers.register_spawned(
            &mut self.world,
            &mut self.trigger_areas,
            &mut self.script_ray_bindings,
            &mut self.connections,
            nodes,
        )
    }

    pub(crate) fn register_spawned_bodies(
        &mut self,
        origin: Vec3,
        nodes: impl IntoIterator<Item = (EntityId, String, SpawnRigidBody3d)>,
    ) -> Result<()> {
        RigidBodies3d::register_spawned(
            &mut self.rigid_bodies,
            &mut self.world,
            &mut self.script_ray_bindings,
            origin,
            nodes,
        )
    }

    pub(crate) fn retire_spawned_bodies(&mut self, nodes: &[EntityId]) -> Result<()> {
        self.bone_triggers.retire_spawned(
            &mut self.world,
            &mut self.trigger_areas,
            &mut self.script_ray_bindings,
            &mut self.connections,
            &mut self.rigid_triggers,
            nodes,
        )?;
        RigidBodies3d::retire_spawned(
            &mut self.rigid_bodies,
            &mut self.world,
            &mut self.script_ray_bindings,
            &mut self.rigid_triggers,
            nodes,
        )
    }
}
