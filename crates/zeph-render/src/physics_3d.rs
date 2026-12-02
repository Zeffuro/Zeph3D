use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::Serialize;
use zeph_physics::{BodyDesc3d, BodyHandle, BodyKind, CollisionLayers, PhysicsWorld3d, Shape3d};
use zeph_scene::{EntityId, FIXED_HZ, Runtime};

use crate::{
    CollisionLayer, Entity, EntityScene,
    character::{TriggerAreas, TriggerConnections},
    components::rigid_body_parent_basis,
    spatial_motors::insert_hierarchy_fixed_boxes,
};

pub(crate) const GRAVITY_3D: Vec3 = Vec3::new(0.0, -9.81, 0.0);

#[derive(Debug, Serialize)]
pub struct RigidBodySnapshot3d<'a> {
    pub entity: &'a str,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
}

pub(crate) fn has_dynamic_body(entity: &Entity) -> bool {
    entity.components.rigid_body_3d().is_some() && entity.components.has_box_collider_3d()
}

pub(crate) struct StandalonePhysics3d {
    pub(crate) world: PhysicsWorld3d,
    pub(crate) rigid_bodies: Option<RigidBodies3d>,
    pub(crate) trigger_areas: TriggerAreas,
    pub(crate) connections: TriggerConnections,
}

impl StandalonePhysics3d {
    pub(crate) fn new(
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
        layers: &[CollisionLayer],
    ) -> Result<Option<Self>> {
        if !scene.entities.iter().any(|entity| {
            has_dynamic_body(entity) || entity.components.character_motor_3d().is_some()
        }) {
            return Ok(None);
        }
        let mut world = PhysicsWorld3d::new(GRAVITY_3D, 1.0 / FIXED_HZ as f32)?;
        let mut trigger_areas = TriggerAreas::default();
        for (entity, body) in insert_hierarchy_fixed_boxes(&mut world, scene, layers)? {
            if entity.components.box_trigger_3d().is_some() {
                trigger_areas.insert(body, &entity.id);
            }
        }
        if let Some(terrain) = &scene.terrain {
            terrain.insert_collider(&mut world, u32::MAX)?;
        }
        world.step();
        let rigid_bodies = RigidBodies3d::insert(&mut world, scene, ids)?;
        Ok(Some(Self {
            world,
            rigid_bodies,
            trigger_areas,
            connections: TriggerConnections::new(
                scene
                    .box_triggers_3d()
                    .map(|(id, trigger)| (id, trigger.connections.as_slice())),
            ),
        }))
    }

    pub(crate) fn step(&mut self, runtime: &mut Runtime) -> Result<()> {
        self.world.step();
        self.world.drain_contact_events().for_each(drop);
        if let Some(bodies) = &self.rigid_bodies {
            bodies.publish(&self.world, runtime)?;
        }
        Ok(())
    }
}

pub(crate) struct RigidBodies3d {
    bodies: Vec<Body>,
    by_handle: HashMap<BodyHandle, usize>,
}

struct Body {
    id: EntityId,
    name: String,
    handle: BodyHandle,
    local_from_world: Mat4,
    inverse_parent_basis: Mat3,
    reflection: Mat3,
}

impl RigidBodies3d {
    pub(crate) fn insert(
        world: &mut PhysicsWorld3d,
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
    ) -> Result<Option<Self>> {
        if !scene.entities.iter().any(has_dynamic_body) {
            return Ok(None);
        }
        let by_name: HashMap<_, _> = ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
        let (order, parents) = scene.layout()?;
        let poses = scene.authored_world_poses(&order, &parents);
        let mut bodies = Vec::new();
        for (index, entity) in scene.entities.iter().enumerate() {
            let Some(settings) = entity
                .components
                .rigid_body_3d()
                .filter(|_| entity.components.has_box_collider_3d())
            else {
                continue;
            };
            let name = &entity.id;
            let id = *by_name
                .get(name.as_str())
                .with_context(|| format!("missing runtime entity {name:?}"))?;
            let parent = parents[index].map_or(Mat4::IDENTITY, |parent| poses[parent].0);
            let parent_basis = rigid_body_parent_basis(parent)
                .with_context(|| format!("Rigid Body 3D on {name:?}"))?;
            let parent_scale = parent.x_axis.truncate().length();
            let local = entity.transform.local();
            // A centered box is invariant under reflection in one of its local axes.
            let reflection =
                Mat3::from_diagonal(Vec3::new(parent_basis.determinant().signum(), 1.0, 1.0));
            let rotation = parent_basis * Mat3::from_quat(local.rotation) * reflection;
            let handle = world
                .insert_body(BodyDesc3d {
                    kind: BodyKind::Dynamic,
                    position: poses[index].0.w_axis.truncate(),
                    rotation: Quat::from_mat3(&rotation).normalize(),
                    ..Default::default()
                })
                .with_context(|| format!("insert Rigid Body 3D on {name:?}"))?;
            world.set_gravity_scale(handle, settings.gravity_scale)?;
            world.enable_ccd(handle)?;
            world
                .insert_shape(
                    handle,
                    Shape3d::Box {
                        half_extents: local.scale.abs() * parent_scale,
                    },
                    CollisionLayers::ALL,
                )
                .with_context(|| format!("insert dynamic Box Collider 3D on {name:?}"))?;
            bodies.push(Body {
                id,
                name: name.clone(),
                handle,
                local_from_world: parent.inverse(),
                inverse_parent_basis: parent_basis.transpose(),
                reflection,
            });
        }
        bodies.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let by_handle = bodies
            .iter()
            .enumerate()
            .map(|(index, body)| (body.handle, index))
            .collect();
        Ok(Some(Self { bodies, by_handle }))
    }

    pub(crate) fn entity_for_handle(&self, handle: BodyHandle) -> Option<&str> {
        self.by_handle
            .get(&handle)
            .map(|&i| self.bodies[i].name.as_str())
    }

    pub(crate) fn publish(&self, world: &PhysicsWorld3d, runtime: &mut Runtime) -> Result<()> {
        for body in &self.bodies {
            let state = world
                .body_state(body.handle)
                .context("missing Rigid Body 3D")?;
            let translation = body.local_from_world.transform_point3(state.position);
            let rotation =
                body.inverse_parent_basis * Mat3::from_quat(state.rotation) * body.reflection;
            runtime.publish_rigid_pose(
                body.id,
                translation,
                Quat::from_mat3(&rotation).normalize(),
            )?;
        }
        Ok(())
    }

    pub(crate) fn snapshots(&self, world: &PhysicsWorld3d) -> Vec<RigidBodySnapshot3d<'_>> {
        self.bodies
            .iter()
            .map(|body| body.snapshot(world))
            .collect()
    }

    pub(crate) fn snapshot(
        &self,
        world: &PhysicsWorld3d,
        name: &str,
    ) -> Option<RigidBodySnapshot3d<'_>> {
        let index = self
            .bodies
            .binary_search_by(|body| body.name.as_str().cmp(name))
            .ok()?;
        Some(self.bodies[index].snapshot(world))
    }
}

impl Body {
    fn snapshot(&self, world: &PhysicsWorld3d) -> RigidBodySnapshot3d<'_> {
        let state = world
            .body_state(self.handle)
            .expect("retained Rigid Body 3D");
        RigidBodySnapshot3d {
            entity: &self.name,
            position: state.position.to_array(),
            rotation: state.rotation.to_array(),
            velocity: state.linear_velocity.to_array(),
        }
    }
}
