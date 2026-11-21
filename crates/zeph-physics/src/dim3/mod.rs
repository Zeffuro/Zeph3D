use glam::{Quat, Vec3, Vec4};
use rapier::math::{Pose, Rotation as BackendRotation, Vector};
use rapier::prelude::{ColliderBuilder, RigidBody};
use rapier3d as rapier;

use crate::{BodyHandle, BodyKind, PhysicsError, ShapeHandle};

#[path = "../world.rs"]
mod world;

pub use world::PhysicsWorld as PhysicsWorld3d;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BodyDesc3d {
    pub kind: BodyKind,
    pub position: Vec3,
    /// Orientation as a quaternion. Insertion normalizes finite nonzero quaternions.
    pub rotation: Quat,
    pub linear_velocity: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyState3d {
    pub position: Vec3,
    pub rotation: Quat,
    pub linear_velocity: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape3d {
    Box { half_extents: Vec3 },
    Ball { radius: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit3d {
    pub body: BodyHandle,
    pub shape: ShapeHandle,
    pub distance: f32,
    pub position: Vec3,
    pub normal: Vec3,
}

use BodyDesc3d as BodyDesc;
use BodyState3d as BodyState;
use Quat as Rotation;
use RayHit3d as RayHit;
use Shape3d as Shape;
use Vec3 as VecN;

fn to_backend(value: VecN) -> Vector {
    Vector::from_array(value.to_array())
}

fn from_backend(value: Vector) -> VecN {
    VecN::from_array(value.to_array())
}

fn pose(position: VecN, rotation: Rotation) -> Result<Pose, PhysicsError> {
    let rotation = Vec4::from_array(rotation.to_array());
    let scale = rotation.abs().max_element();
    if !position.is_finite() || !rotation.is_finite() || scale == 0.0 {
        return Err(PhysicsError::InvalidPose);
    }
    let rotation = (rotation / scale).normalize();
    Ok(Pose::from_parts(
        to_backend(position),
        BackendRotation::from_array(rotation.to_array()),
    ))
}

fn state(body: &RigidBody) -> BodyState {
    BodyState {
        position: from_backend(body.translation()),
        rotation: Quat::from_array(body.rotation().to_array()),
        linear_velocity: from_backend(body.linvel()),
    }
}

fn collider(shape: Shape) -> Result<ColliderBuilder, PhysicsError> {
    match shape {
        Shape::Box { half_extents }
            if half_extents.is_finite() && half_extents.min_element() > 0.0 =>
        {
            Ok(ColliderBuilder::cuboid(
                half_extents.x,
                half_extents.y,
                half_extents.z,
            ))
        }
        Shape::Ball { radius } if radius.is_finite() && radius > 0.0 => {
            Ok(ColliderBuilder::ball(radius))
        }
        _ => Err(PhysicsError::InvalidShape),
    }
}
