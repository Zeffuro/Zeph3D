use zeph_gameplay::runtime_entities::RayQuery3d;
use zeph_physics::PhysicsError;

use crate::EntityId;

pub struct SceneRayHit3d {
    pub entity: Option<EntityId>,
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
}

pub trait RaycastSource3d {
    fn cast(&self, ray: RayQuery3d, owner: EntityId)
    -> Result<Option<SceneRayHit3d>, PhysicsError>;
}

#[cfg(any(feature = "luau", feature = "wasm"))]
mod script;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub use script::with_ray_source;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) use script::{
    RuntimeEntityState, RuntimePropertyWrites, allocate_runtime_entity, has_source,
};

#[cfg(not(any(feature = "luau", feature = "wasm")))]
pub fn with_ray_source<R>(_: &dyn RaycastSource3d, run: impl FnOnce() -> R) -> R {
    run()
}
