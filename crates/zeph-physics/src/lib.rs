#![forbid(unsafe_code)]
#![expect(
    clippy::duplicate_mod,
    reason = "compile shared world logic against both dimensions"
)]

mod dim2;
mod dim3;

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

pub use dim2::{BodyDesc2d, BodyState2d, PhysicsWorld2d, RayHit2d, Shape2d};
pub use dim3::{BodyDesc3d, BodyState3d, PhysicsWorld3d, RayHit3d, Shape3d};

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

/// A live collision shape in the world that created it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ShapeHandle(Identity);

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
    InvalidRay,
    ForeignBody(BodyHandle),
    ForeignShape(ShapeHandle),
    StaleBody(BodyHandle),
    StaleShape(ShapeHandle),
}

impl fmt::Display for PhysicsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidStep => "the fixed time step must be positive with a finite reciprocal",
            Self::InvalidGravity => "gravity must be finite",
            Self::InvalidPose => "position and rotation must form a finite pose",
            Self::InvalidVelocity => "linear velocity must be finite",
            Self::InvalidShape => "shape dimensions must be finite and positive",
            Self::InvalidRay => {
                "a ray needs a finite origin, nonzero finite direction, and finite nonnegative range"
            }
            Self::ForeignBody(_) => "the body belongs to another physics world",
            Self::ForeignShape(_) => "the shape belongs to another physics world",
            Self::StaleBody(_) => "the body is no longer live",
            Self::StaleShape(_) => "the shape is no longer live",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for PhysicsError {}

fn next_world() -> u64 {
    static NEXT_WORLD: AtomicU64 = AtomicU64::new(1);
    NEXT_WORLD
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("physics world identifier space exhausted")
}
