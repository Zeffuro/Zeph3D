use glam::Vec2;
use rapier::math::{Pose, Vector};
use rapier::prelude::{ColliderBuilder, RigidBody};
use rapier2d as rapier;

use crate::{BodyHandle, BodyKind, PhysicsError, ShapeHandle};

#[path = "../world.rs"]
mod world;

pub use world::PhysicsWorld as PhysicsWorld2d;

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
    Box { half_extents: Vec2 },
    Ball { radius: f32 },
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
        _ => Err(PhysicsError::InvalidShape),
    }
}
