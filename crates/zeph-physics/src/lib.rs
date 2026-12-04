#![forbid(unsafe_code)]
#![expect(
    clippy::duplicate_mod,
    reason = "compile shared world logic against both dimensions"
)]

mod constraints;
mod dim2;
mod dim3;

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

pub use constraints::{
    FixedDesc2d, FixedDesc3d, JointFrame2d, JointFrame3d, SliderDesc2d, SliderDesc3d,
};
pub use dim2::{BodyDesc2d, BodyState2d, HingeDesc2d, PhysicsWorld2d, RayHit2d, Shape2d};
pub use dim3::{
    BodyDesc3d, BodyState3d, BoxFace3d, CharacterMotor3d, HingeDesc3d, MotorConfig3d,
    MotorIntent3d, MotorShape3d, MotorState3d, PhysicsWorld3d, RayHit3d, Shape3d, sphere_cast_box,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BodyKind {
    Static,
    #[default]
    Dynamic,
    /// Moves according to its assigned velocity and pushes dynamic bodies.
    Kinematic,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct Identity {
    world: u64,
    serial: u64,
    backend: (u32, u32),
}

/// A live rigid body in the world that created it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BodyHandle(Identity);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RayFilter {
    pub mask: u32,
    pub include_sensors: bool,
    pub exclude_body: Option<BodyHandle>,
}

impl Default for RayFilter {
    fn default() -> Self {
        Self {
            mask: u32::MAX,
            include_sensors: true,
            exclude_body: None,
        }
    }
}

/// A live collision shape in the world that created it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ShapeHandle(Identity);

/// A live joint in the world that created it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct JointHandle(Identity);

/// Shapes interact when each shape's membership intersects the other's mask.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CollisionLayers {
    pub membership: u32,
    pub mask: u32,
}

impl CollisionLayers {
    pub const ALL: Self = Self::new(u32::MAX, u32::MAX);

    pub const fn new(membership: u32, mask: u32) -> Self {
        Self { membership, mask }
    }
}

impl Default for CollisionLayers {
    fn default() -> Self {
        Self::ALL
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContactKind {
    Started,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContactEvent {
    pub kind: ContactKind,
    pub shapes: [ShapeHandle; 2],
    /// The body at each index owns the shape at the same index.
    pub bodies: [BodyHandle; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhysicsError {
    InvalidStep,
    InvalidGravity,
    InvalidPose,
    InvalidVelocity,
    InvalidShape,
    InvalidJoint,
    InvalidTriangleMesh,
    NonStaticMeshBody(BodyHandle),
    InvalidRay,
    InvalidShapeCast,
    InvalidMotorConfig,
    InvalidMotorIntent,
    CharacterOverlap,
    NonKinematicBody(BodyHandle),
    InvalidMotorShape(ShapeHandle),
    MotionOverlap,
    ForeignBody(BodyHandle),
    ForeignShape(ShapeHandle),
    ForeignJoint(JointHandle),
    StaleBody(BodyHandle),
    StaleShape(ShapeHandle),
    StaleJoint(JointHandle),
}

impl fmt::Display for PhysicsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidStep => "the fixed time step must be positive with a finite reciprocal",
            Self::InvalidGravity => "gravity must be finite",
            Self::InvalidPose => "position and rotation must form a finite pose",
            Self::InvalidVelocity => "linear velocity must be finite",
            Self::InvalidShape => "shape dimensions must be finite and positive",
            Self::InvalidJoint => {
                "joint needs distinct bodies, valid local frames and ordered limits"
            }
            Self::InvalidTriangleMesh => {
                "the triangle mesh needs bounded finite vertices and valid nondegenerate triangles"
            }
            Self::NonStaticMeshBody(_) => "triangle meshes require a static body",
            Self::InvalidRay => {
                "a ray needs a finite origin, nonzero finite direction, and finite nonnegative range"
            }
            Self::InvalidShapeCast => {
                "a sphere cast needs a finite origin, nonzero finite direction, finite nonnegative range, and finite positive radius"
            }
            Self::InvalidMotorConfig => {
                "the character motor has invalid dimensions or movement settings"
            }
            Self::InvalidMotorIntent => "character movement must be finite",
            Self::CharacterOverlap => {
                "the character capsule overlaps blocking geometry beyond its recovery limit"
            }
            Self::NonKinematicBody(_) => "swept movement requires a kinematic body",
            Self::InvalidMotorShape(_) => {
                "swept movement requires a solid shape on the moving body"
            }
            Self::MotionOverlap => "the moving shape overlaps blocking geometry",
            Self::ForeignBody(_) => "the body belongs to another physics world",
            Self::ForeignShape(_) => "the shape belongs to another physics world",
            Self::ForeignJoint(_) => "the joint belongs to another physics world",
            Self::StaleBody(_) => "the body is no longer live",
            Self::StaleShape(_) => "the shape is no longer live",
            Self::StaleJoint(_) => "the joint is no longer live",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for PhysicsError {}

fn valid_axial_shape(half_height: f32, radius: f32) -> bool {
    half_height.is_finite() && half_height > 0.0 && radius.is_finite() && radius > 0.0
}

fn next_world() -> u64 {
    static NEXT_WORLD: AtomicU64 = AtomicU64::new(1);
    NEXT_WORLD
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("physics world identifier space exhausted")
}
