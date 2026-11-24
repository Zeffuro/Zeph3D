use std::mem;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{Geometry, Scene, colliders, materials};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PhysicsCollider<V = [f32; 3]> {
    Box {
        half_extents: V,
    },
    Ball {
        radius: f32,
    },
    /// Local Y axis, with half height measured between the cap centers.
    Capsule {
        half_height: f32,
        radius: f32,
    },
    /// Local Y axis, with half height measured to a flat cap.
    Cylinder {
        half_height: f32,
        radius: f32,
    },
}

impl<V> PhysicsCollider<V> {
    fn map_extents<U>(self, map: impl FnOnce(V) -> U) -> PhysicsCollider<U> {
        match self {
            Self::Box { half_extents } => PhysicsCollider::Box {
                half_extents: map(half_extents),
            },
            Self::Ball { radius } => PhysicsCollider::Ball { radius },
            Self::Capsule {
                half_height,
                radius,
            } => PhysicsCollider::Capsule {
                half_height,
                radius,
            },
            Self::Cylinder {
                half_height,
                radius,
            } => PhysicsCollider::Cylinder {
                half_height,
                radius,
            },
        }
    }
}

impl<const D: usize> PhysicsCollider<[f32; D]> {
    pub(super) fn validate(self) -> Result<(usize, usize)> {
        let dimension = |v: f32| (0.01..=25.0).contains(&v);
        let is_3d = D == 3;
        Ok(match self {
            Self::Box { half_extents } => {
                ensure!(
                    half_extents.into_iter().all(dimension),
                    "invalid box half extents"
                );
                if is_3d { (36, 12 * 6) } else { (6, 4 * 6) }
            }
            Self::Ball { radius } => {
                ensure!(dimension(radius), "invalid ball radius");
                if is_3d {
                    (materials::SPHERE_VERTICES, 3 * colliders::SPHERE_EDGES * 6)
                } else {
                    (colliders::CIRCLE_EDGES * 3, colliders::CIRCLE_EDGES * 6)
                }
            }
            Self::Capsule {
                half_height,
                radius,
            } => {
                ensure!(
                    dimension(half_height) && dimension(radius),
                    "invalid capsule dimensions"
                );
                if is_3d {
                    colliders::CAPSULE_3D_BUDGET
                } else {
                    colliders::CAPSULE_2D_BUDGET
                }
            }
            Self::Cylinder {
                half_height,
                radius,
            } => {
                ensure!(is_3d, "cylinders require 3D physics");
                ensure!(
                    dimension(half_height) && dimension(radius),
                    "invalid cylinder dimensions"
                );
                colliders::CYLINDER_BUDGET
            }
        })
    }
}

impl Scene {
    /// Returns XYZ box extents for editing, with zero Z for a 2D collider.
    pub fn physics_collider(&self, body: usize) -> Option<PhysicsCollider> {
        match &self.geometry {
            Geometry::Physics2d(scene) => Some(
                scene
                    .bodies
                    .get(body)?
                    .collider
                    .map_extents(|[x, y]| [x, y, 0.0]),
            ),
            Geometry::Physics3d(scene) => Some(scene.bodies.get(body)?.collider),
            _ => None,
        }
    }

    pub(crate) fn swap_physics_collider(
        &mut self,
        body: usize,
        collider: PhysicsCollider,
    ) -> Result<PhysicsCollider> {
        let missing_body = "physics body index not found";
        match &mut self.geometry {
            Geometry::Physics2d(scene) => {
                if let PhysicsCollider::Box {
                    half_extents: [_, _, z],
                } = collider
                {
                    ensure!(z == 0.0, "2D box half extents must have zero Z");
                }
                let target = &mut scene.bodies.get_mut(body).context(missing_body)?.collider;
                let previous = mem::replace(target, collider.map_extents(|[x, y, _]| [x, y]));
                Ok(previous.map_extents(|[x, y]| [x, y, 0.0]))
            }
            Geometry::Physics3d(scene) => {
                let target = &mut scene.bodies.get_mut(body).context(missing_body)?.collider;
                Ok(mem::replace(target, collider))
            }
            _ => anyhow::bail!("scene has no physics bodies"),
        }
    }

    pub(crate) fn replace_physics_collider(
        &mut self,
        body: usize,
        collider: PhysicsCollider,
    ) -> Result<PhysicsCollider> {
        let previous = self.swap_physics_collider(body, collider)?;
        if let Err(error) = self.validate() {
            self.swap_physics_collider(body, previous)?;
            return Err(error);
        }
        Ok(previous)
    }
}
