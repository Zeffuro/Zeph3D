use anyhow::{Result, bail, ensure};
use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use zeph_physics::{HingeDesc2d, HingeDesc3d};
use zeph_rhi::MAX_VERTICES;
use zeph_scene::{
    LocalTransform, Runtime, Visual,
    physics::{
        BodyDesc2d, BodyDesc3d, BodyKind, PhysicsWorld2d, PhysicsWorld3d, STEP_SECONDS, Shape2d,
        Shape3d,
    },
};

mod constraints;
mod hinges;
mod layers;
mod shapes;
#[cfg(test)]
mod tests;

pub use constraints::{
    ConstraintMotion, MAX_PHYSICS_JOINTS, PhysicsConstraint, PhysicsConstraints,
};
pub use hinges::{MAX_PHYSICS_HINGES, PhysicsHinge, PhysicsHinges};
pub(crate) use layers::layer_mask;
pub use layers::{ColliderFilter, CollisionLayer, MAX_COLLISION_LAYERS};
pub use shapes::PhysicsCollider;

use shapes::PhysicsCollider as Collider;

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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<PhysicsHinge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<PhysicsConstraint>,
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
    #[serde(default, skip_serializing_if = "ColliderFilter::is_default")]
    pub filter: ColliderFilter,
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

pub(super) fn validate_2d(definition: &Physics2d) -> Result<()> {
    check(definition)
}

pub(super) fn validate_3d(definition: &Physics3d) -> Result<()> {
    check(definition)
}

fn check<const D: usize>(definition: &Physics<[f32; D]>) -> Result<()> {
    let bounded = |v: f32| v.abs() <= 100.0;
    ensure!(
        definition.gravity.into_iter().all(bounded),
        "physics gravity outside the supported range"
    );
    ensure!(
        (1..=64).contains(&definition.bodies.len()),
        "physics scenes require 1 to 64 bodies"
    );
    ensure!(
        definition.joints.len() + definition.constraints.len() <= MAX_PHYSICS_JOINTS,
        "physics scenes support up to {MAX_PHYSICS_JOINTS} joints"
    );
    for joint in &definition.joints {
        joint.validate(definition.bodies.len(), D == 3)?;
    }
    for constraint in &definition.constraints {
        constraint.validate(definition.bodies.len(), D == 3)?;
    }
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
        let (body_fill, body_wire) = body.collider.validate()?;
        fill += body_fill;
        wire += body_wire;
    }
    ensure!(
        fill.max(
            wire + definition.joints.len() * PhysicsHinge::DEBUG_VERTICES
                + definition.constraints.len() * PhysicsConstraint::DEBUG_VERTICES
        ) <= MAX_VERTICES,
        "physics scene exceeds the vertex budget"
    );
    Ok(())
}

impl Physics2d {
    pub fn spawn(&self, runtime: &mut Runtime, layers: &[CollisionLayer]) -> Result<()> {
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
                Collider::Capsule {
                    half_height,
                    radius,
                } => Shape2d::Capsule {
                    half_height,
                    radius,
                },
                Collider::Cylinder { .. } => bail!("cylinders require 3D physics"),
            };
            let layers = body.filter.resolve(layers)?;
            world.insert_shape_with_sensor(handle, shape, layers, body.filter.sensor)?;
            let entity = runtime.spawn(
                None,
                LocalTransform::default(),
                None,
                Some(Visual::Collider(index as u32)),
            )?;
            bindings.push((entity, handle));
        }
        for joint in &self.joints {
            world.insert_hinge(
                joint.bodies.map(|index| bindings[index].1),
                HingeDesc2d {
                    local_anchors: joint
                        .local_anchors
                        .map(|anchor| Vec3::from_array(anchor).truncate()),
                    contacts_enabled: joint.contacts_enabled,
                },
            )?;
        }
        for constraint in &self.constraints {
            constraint.bind_2d(&mut world, constraint.bodies.map(|index| bindings[index].1))?;
        }
        runtime.bind_physics_2d(world, bindings)
    }
}

impl Physics3d {
    pub fn spawn(&self, runtime: &mut Runtime, layers: &[CollisionLayer]) -> Result<()> {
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
                Collider::Capsule {
                    half_height,
                    radius,
                } => Shape3d::Capsule {
                    half_height,
                    radius,
                },
                Collider::Cylinder {
                    half_height,
                    radius,
                } => Shape3d::Cylinder {
                    half_height,
                    radius,
                },
            };
            let layers = body.filter.resolve(layers)?;
            world.insert_shape_with_sensor(handle, shape, layers, body.filter.sensor)?;
            let entity = runtime.spawn(
                None,
                LocalTransform::default(),
                None,
                Some(Visual::Collider(index as u32)),
            )?;
            bindings.push((entity, handle));
        }
        for joint in &self.joints {
            world.insert_hinge(
                joint.bodies.map(|index| bindings[index].1),
                HingeDesc3d {
                    local_anchors: joint.local_anchors.map(Vec3::from_array),
                    local_axes: joint.axes().map(Vec3::from_array),
                    contacts_enabled: joint.contacts_enabled,
                },
            )?;
        }
        for constraint in &self.constraints {
            constraint.bind_3d(&mut world, constraint.bodies.map(|index| bindings[index].1))?;
        }
        runtime.bind_physics_3d(world, bindings)
    }
}
