use std::mem;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{Geometry, Scene};

pub const MAX_PHYSICS_HINGES: usize = super::MAX_PHYSICS_JOINTS;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicsHinge {
    pub bodies: [usize; 2],
    pub local_anchors: [[f32; 3]; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_axes: Option<[[f32; 3]; 2]>,
    #[serde(default)]
    pub contacts_enabled: bool,
}

impl PhysicsHinge {
    pub(super) const DEBUG_VERTICES: usize = 18;

    pub(crate) fn axes(self) -> [[f32; 3]; 2] {
        self.local_axes.unwrap_or([[0.0, 0.0, 1.0]; 2])
    }

    pub(super) fn validate(&self, bodies: usize, is_3d: bool) -> Result<()> {
        ensure!(
            self.bodies[0] != self.bodies[1] && self.bodies.iter().all(|index| *index < bodies),
            "a hinge needs two different body indices in the physics scene"
        );
        ensure!(
            self.local_anchors
                .iter()
                .flatten()
                .all(|value| (-100.0..=100.0).contains(value)),
            "hinge anchors must be within -100..=100"
        );
        if is_3d {
            ensure!(
                self.axes()
                    .into_iter()
                    .all(|axis| axis.into_iter().any(|value| value != 0.0)
                        && axis.iter().all(|value| (-100.0..=100.0).contains(value))),
                "each hinge axis must be bounded and nonzero"
            );
        } else {
            ensure!(
                self.local_axes.is_none()
                    && self.local_anchors.iter().all(|anchor| anchor[2] == 0.0),
                "2D hinges use XY anchors with zero Z and an implicit rotation axis"
            );
        }
        Ok(())
    }
}

pub struct PhysicsHinges<'a> {
    pub joints: &'a [PhysicsHinge],
    pub body_count: usize,
    pub is_3d: bool,
    pub constraints_count: usize,
}

impl Scene {
    pub fn physics_hinges(&self) -> Option<PhysicsHinges<'_>> {
        let (joints, body_count, is_3d, constraints_count) = match &self.geometry {
            Geometry::Physics2d(scene) => (
                scene.joints.as_slice(),
                scene.bodies.len(),
                false,
                scene.constraints.len(),
            ),
            Geometry::Physics3d(scene) => (
                scene.joints.as_slice(),
                scene.bodies.len(),
                true,
                scene.constraints.len(),
            ),
            _ => return None,
        };
        Some(PhysicsHinges {
            joints,
            body_count,
            is_3d,
            constraints_count,
        })
    }

    pub(crate) fn physics_hinges_mut(&mut self) -> Option<&mut Vec<PhysicsHinge>> {
        match &mut self.geometry {
            Geometry::Physics2d(scene) => Some(&mut scene.joints),
            Geometry::Physics3d(scene) => Some(&mut scene.joints),
            _ => None,
        }
    }

    pub(crate) fn replace_physics_hinges(
        &mut self,
        joints: Vec<PhysicsHinge>,
    ) -> Result<Vec<PhysicsHinge>> {
        let current = self
            .physics_hinges_mut()
            .context("scene has no physics bodies")?;
        let previous = mem::replace(current, joints);
        if let Err(error) = self.validate() {
            *self
                .physics_hinges_mut()
                .expect("physics geometry was retained") = previous;
            return Err(error);
        }
        Ok(previous)
    }
}
