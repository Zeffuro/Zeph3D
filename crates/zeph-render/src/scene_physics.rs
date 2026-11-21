use anyhow::{Result, ensure};
use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use zeph_rhi::MAX_VERTICES;
use zeph_scene::{
    LocalTransform, Runtime, Visual,
    physics::{
        BodyDesc2d, BodyDesc3d, BodyKind, CollisionLayers, PhysicsWorld2d, PhysicsWorld3d,
        STEP_SECONDS, Shape2d, Shape3d,
    },
};

use crate::{colliders, materials};

#[cfg(test)]
mod tests;

pub(super) type Physics2d = Physics<[f32; 2]>;
pub(super) type Physics3d = Physics<[f32; 3]>;

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(deserialize = "V: Deserialize<'de> + Default")
)]
pub(super) struct Physics<V> {
    gravity: V,
    pub bodies: Vec<Body<V>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Body<V> {
    #[serde(default)]
    kind: Motion,
    position: V,
    #[serde(default)]
    velocity: V,
    #[serde(default)]
    rotation: f32,
    pub collider: Collider<V>,
    pub color: [f32; 3],
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Motion {
    Static,
    #[default]
    Dynamic,
    Kinematic,
}

impl From<Motion> for BodyKind {
    fn from(value: Motion) -> Self {
        match value {
            Motion::Static => Self::Static,
            Motion::Dynamic => Self::Dynamic,
            Motion::Kinematic => Self::Kinematic,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Collider<V> {
    Box { half_extents: V },
    Ball { radius: f32 },
}

pub(super) fn validate_2d(definition: &Physics2d) -> Result<()> {
    check(
        definition,
        6,
        colliders::CIRCLE_EDGES * 3,
        4 * 6,
        colliders::CIRCLE_EDGES * 6,
    )
}

pub(super) fn validate_3d(definition: &Physics3d) -> Result<()> {
    check(
        definition,
        36,
        materials::SPHERE_VERTICES,
        12 * 6,
        3 * colliders::SPHERE_EDGES * 6,
    )
}

fn check<const D: usize>(
    definition: &Physics<[f32; D]>,
    box_fill: usize,
    ball_fill: usize,
    box_wire: usize,
    ball_wire: usize,
) -> Result<()> {
    let bounded = |v: f32| v.abs() <= 100.0;
    let dimension = |v: f32| (0.01..=25.0).contains(&v);
    ensure!(
        definition.gravity.into_iter().all(bounded),
        "physics gravity outside the supported range"
    );
    ensure!(
        (1..=64).contains(&definition.bodies.len()),
        "physics scenes require 1 to 64 bodies"
    );
    let mut fill = 0;
    let mut wire = 0;
    for body in &definition.bodies {
        ensure!(
            body.position.into_iter().chain(body.velocity).all(bounded)
                && body.rotation.abs() <= std::f32::consts::TAU,
            "physics body pose or velocity outside the supported range"
        );
        ensure!(
            body.color
                .into_iter()
                .all(|value| (0.0..=1.0).contains(&value)),
            "physics body color must be in 0..=1"
        );
        match body.collider {
            Collider::Box { half_extents } => {
                ensure!(
                    half_extents.into_iter().all(dimension),
                    "invalid box half extents"
                );
                fill += box_fill;
                wire += box_wire;
            }
            Collider::Ball { radius } => {
                ensure!(dimension(radius), "invalid ball radius");
                fill += ball_fill;
                wire += ball_wire;
            }
        }
    }
    ensure!(
        fill.max(wire) <= MAX_VERTICES,
        "physics scene exceeds the vertex budget"
    );
    Ok(())
}

impl Physics2d {
    pub fn spawn(&self, runtime: &mut Runtime) -> Result<()> {
        let mut world = PhysicsWorld2d::new(Vec2::from_array(self.gravity), STEP_SECONDS)?;
        let mut bindings = Vec::with_capacity(self.bodies.len());
        for (index, body) in self.bodies.iter().enumerate() {
            let handle = world.insert_body(BodyDesc2d {
                kind: body.kind.into(),
                position: Vec2::from_array(body.position),
                rotation: body.rotation,
                linear_velocity: Vec2::from_array(body.velocity),
            })?;
            let shape = match body.collider {
                Collider::Box { half_extents } => Shape2d::Box {
                    half_extents: Vec2::from_array(half_extents),
                },
                Collider::Ball { radius } => Shape2d::Ball { radius },
            };
            world.insert_shape(handle, shape, CollisionLayers::ALL)?;
            let entity = runtime.spawn(
                None,
                LocalTransform::default(),
                None,
                Some(Visual::Collider(index as u32)),
            )?;
            bindings.push((entity, handle));
        }
        runtime.bind_physics_2d(world, bindings)
    }
}

impl Physics3d {
    pub fn spawn(&self, runtime: &mut Runtime) -> Result<()> {
        let mut world = PhysicsWorld3d::new(Vec3::from_array(self.gravity), STEP_SECONDS)?;
        let mut bindings = Vec::with_capacity(self.bodies.len());
        for (index, body) in self.bodies.iter().enumerate() {
            let handle = world.insert_body(BodyDesc3d {
                kind: body.kind.into(),
                position: Vec3::from_array(body.position),
                rotation: Quat::from_rotation_z(body.rotation),
                linear_velocity: Vec3::from_array(body.velocity),
            })?;
            let shape = match body.collider {
                Collider::Box { half_extents } => Shape3d::Box {
                    half_extents: Vec3::from_array(half_extents),
                },
                Collider::Ball { radius } => Shape3d::Ball { radius },
            };
            world.insert_shape(handle, shape, CollisionLayers::ALL)?;
            let entity = runtime.spawn(
                None,
                LocalTransform::default(),
                None,
                Some(Visual::Collider(index as u32)),
            )?;
            bindings.push((entity, handle));
        }
        runtime.bind_physics_3d(world, bindings)
    }
}
