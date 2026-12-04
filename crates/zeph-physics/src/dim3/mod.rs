use glam::{Quat, Vec3, Vec4};
use rapier::math::{Pose, Rotation as BackendRotation, Vector};
use rapier::prelude::{
    ColliderBuilder, GenericJoint, GenericJointBuilder, JointAxesMask, RigidBody,
};
use rapier3d as rapier;

use crate::{BodyHandle, BodyKind, PhysicsError, ShapeHandle};

mod motor;
mod query;
mod trimesh;
#[path = "../world.rs"]
mod world;

pub use motor::{CharacterMotor3d, MotorConfig3d, MotorIntent3d, MotorShape3d, MotorState3d};
pub use query::{BoxFace3d, sphere_cast_box};
pub use world::PhysicsWorld as PhysicsWorld3d;

impl PhysicsWorld3d {
    pub fn set_gravity_scale(&mut self, body: BodyHandle, scale: f32) -> Result<(), PhysicsError> {
        if !scale.is_finite() {
            return Err(PhysicsError::InvalidGravity);
        }
        let handle = self.resolve_body(body)?;
        self.backend.bodies[handle].set_gravity_scale(scale, true);
        Ok(())
    }

    pub fn enable_ccd(&mut self, body: BodyHandle) -> Result<(), PhysicsError> {
        let handle = self.resolve_body(body)?;
        self.backend.bodies[handle].enable_ccd(true);
        Ok(())
    }
}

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
    Box {
        half_extents: Vec3,
    },
    Ball {
        radius: f32,
    },
    /// Local Y axis. Half height excludes the two round caps.
    Capsule {
        half_height: f32,
        radius: f32,
    },
    /// Local Y axis. Half height ends at the two flat caps.
    Cylinder {
        half_height: f32,
        radius: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HingeDesc3d {
    pub local_anchors: [Vec3; 2],
    pub local_axes: [Vec3; 2],
    pub contacts_enabled: bool,
}

impl Default for HingeDesc3d {
    fn default() -> Self {
        Self {
            local_anchors: [Vec3::ZERO; 2],
            local_axes: [Vec3::Z; 2],
            contacts_enabled: false,
        }
    }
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
use HingeDesc3d as Hinge;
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

fn hinge(desc: Hinge) -> Result<GenericJoint, PhysicsError> {
    let [first, second] = desc.local_anchors;
    let normalize = |axis: Vec3| {
        let scale = axis.abs().max_element();
        (axis.is_finite() && scale > 0.0).then(|| (axis / scale).normalize())
    };
    let [Some(axis1), Some(axis2)] = desc.local_axes.map(normalize) else {
        return Err(PhysicsError::InvalidJoint);
    };
    if !first.is_finite() || !second.is_finite() {
        return Err(PhysicsError::InvalidJoint);
    }
    Ok(
        GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES)
            .local_anchor1(to_backend(first))
            .local_anchor2(to_backend(second))
            .local_axis1(to_backend(axis1))
            .local_axis2(to_backend(axis2))
            .contacts_enabled(desc.contacts_enabled)
            .build(),
    )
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
        Shape::Capsule {
            half_height,
            radius,
        } if crate::valid_axial_shape(half_height, radius)
            && (half_height + radius).is_finite() =>
        {
            Ok(ColliderBuilder::capsule_y(half_height, radius))
        }
        Shape::Cylinder {
            half_height,
            radius,
        } if crate::valid_axial_shape(half_height, radius) => {
            Ok(ColliderBuilder::cylinder(half_height, radius))
        }
        _ => Err(PhysicsError::InvalidShape),
    }
}
