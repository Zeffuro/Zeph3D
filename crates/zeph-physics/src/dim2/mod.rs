use glam::Vec2;
use rapier::math::{Pose, Vector};
use rapier::prelude::{ColliderBuilder, GenericJoint, RevoluteJointBuilder, RigidBody};
use rapier2d as rapier;

use crate::{BodyHandle, BodyKind, PhysicsError, ShapeHandle};

mod motor;
#[path = "../world.rs"]
mod world;

pub use world::PhysicsWorld as PhysicsWorld2d;

impl PhysicsWorld2d {
    pub fn set_gravity_scale(&mut self, body: BodyHandle, scale: f32) -> Result<(), PhysicsError> {
        if !scale.is_finite() {
            return Err(PhysicsError::InvalidGravity);
        }
        let handle = self.resolve_body(body)?;
        self.backend.bodies[handle].set_gravity_scale(scale, true);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BodyDesc2d {
    pub kind: BodyKind,
    pub position: Vec2,
    /// Orientation in radians.
    pub rotation: f32,
    pub linear_velocity: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyState2d {
    pub position: Vec2,
    /// Orientation in radians.
    pub rotation: f32,
    pub linear_velocity: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape2d {
    Box {
        half_extents: Vec2,
    },
    Ball {
        radius: f32,
    },
    /// Local Y axis. Half height excludes the two round caps.
    Capsule {
        half_height: f32,
        radius: f32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HingeDesc2d {
    pub local_anchors: [Vec2; 2],
    pub contacts_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit2d {
    pub body: BodyHandle,
    pub shape: ShapeHandle,
    pub distance: f32,
    pub position: Vec2,
    pub normal: Vec2,
}

use BodyDesc2d as BodyDesc;
use BodyState2d as BodyState;
use HingeDesc2d as Hinge;
use RayHit2d as RayHit;
use Shape2d as Shape;
use Vec2 as VecN;

type Rotation = f32;

fn to_backend(value: VecN) -> Vector {
    Vector::from_array(value.to_array())
}

fn from_backend(value: Vector) -> VecN {
    VecN::from_array(value.to_array())
}

fn pose(position: VecN, rotation: Rotation) -> Result<Pose, PhysicsError> {
    if !position.is_finite() || !rotation.is_finite() {
        return Err(PhysicsError::InvalidPose);
    }
    Ok(Pose::new(to_backend(position), rotation))
}

fn state(body: &RigidBody) -> BodyState {
    BodyState {
        position: from_backend(body.translation()),
        rotation: body.rotation().angle(),
        linear_velocity: from_backend(body.linvel()),
    }
}

fn hinge(desc: Hinge) -> Result<GenericJoint, PhysicsError> {
    let [first, second] = desc.local_anchors;
    if !first.is_finite() || !second.is_finite() {
        return Err(PhysicsError::InvalidJoint);
    }
    Ok(RevoluteJointBuilder::new()
        .local_anchor1(to_backend(first))
        .local_anchor2(to_backend(second))
        .contacts_enabled(desc.contacts_enabled)
        .into())
}

fn collider(shape: Shape) -> Result<ColliderBuilder, PhysicsError> {
    match shape {
        Shape::Box { half_extents }
            if half_extents.is_finite() && half_extents.min_element() > 0.0 =>
        {
            Ok(ColliderBuilder::cuboid(half_extents.x, half_extents.y))
        }
        Shape::Ball { radius } if radius.is_finite() && radius > 0.0 => {
            Ok(ColliderBuilder::ball(radius))
        }
        Shape::Capsule {
            half_height,
            radius,
        } if crate::valid_axial_shape(half_height, radius)
            && (half_height + radius).is_finite() =>
        {
            Ok(ColliderBuilder::capsule_y(half_height, radius))
        }
        _ => Err(PhysicsError::InvalidShape),
    }
}
