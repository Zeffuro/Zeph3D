use std::mem;

use anyhow::{Context, Result, ensure};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};
use zeph_physics::{
    FixedDesc2d, FixedDesc3d, JointFrame2d, JointFrame3d, SliderDesc2d, SliderDesc3d,
};
use zeph_scene::physics::{BodyHandle, PhysicsWorld2d, PhysicsWorld3d};

use crate::{Geometry, Scene};

pub const MAX_PHYSICS_JOINTS: usize = 64;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConstraintMotion {
    Fixed,
    Slider {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<[f32; 2]>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicsConstraint {
    pub bodies: [usize; 2],
    pub local_anchors: [[f32; 3]; 2],
    #[serde(default)]
    pub local_euler_degrees: [[f32; 3]; 2],
    pub motion: ConstraintMotion,
    #[serde(default)]
    pub contacts_enabled: bool,
}

impl PhysicsConstraint {
    pub(super) const DEBUG_VERTICES: usize = 18;

    pub(crate) fn orientation(self, endpoint: usize) -> Quat {
        let [x, y, z] = self.local_euler_degrees[endpoint].map(f32::to_radians);
        Quat::from_euler(EulerRot::XYZ, x, y, z)
    }

    pub(super) fn validate(&self, body_count: usize, is_3d: bool) -> Result<()> {
        ensure!(
            self.bodies[0] != self.bodies[1] && self.bodies.iter().all(|index| *index < body_count),
            "a constraint needs two different body indices in the physics scene"
        );
        ensure!(
            self.local_anchors
                .iter()
                .flatten()
                .all(|value| (-100.0..=100.0).contains(value)),
            "constraint anchors must be within -100..=100"
        );
        ensure!(
            self.local_euler_degrees
                .iter()
                .flatten()
                .all(|value| (-360.0..=360.0).contains(value)),
            "constraint frame angles must be within -360..=360 degrees"
        );
        if !is_3d {
            ensure!(
                self.local_anchors.iter().all(|anchor| anchor[2] == 0.0)
                    && self
                        .local_euler_degrees
                        .iter()
                        .all(|angles| angles[..2] == [0.0; 2]),
                "2D constraints use XY anchors and Z rotation"
            );
        }
        if let ConstraintMotion::Slider {
            limits: Some([min, max]),
        } = self.motion
        {
            ensure!(
                (-100.0..=100.0).contains(&min) && (-100.0..=100.0).contains(&max) && min <= max,
                "slider limits must be ordered within -100..=100"
            );
        }
        Ok(())
    }

    pub(super) fn bind_2d(self, world: &mut PhysicsWorld2d, bodies: [BodyHandle; 2]) -> Result<()> {
        let local_frames = [0, 1].map(|index| JointFrame2d {
            anchor: Vec3::from_array(self.local_anchors[index]).truncate(),
            orientation: self.local_euler_degrees[index][2].to_radians(),
        });
        let contacts_enabled = self.contacts_enabled;
        match self.motion {
            ConstraintMotion::Fixed => world.insert_fixed(
                bodies,
                FixedDesc2d {
                    local_frames,
                    contacts_enabled,
                },
            )?,
            ConstraintMotion::Slider { limits } => world.insert_slider(
                bodies,
                SliderDesc2d {
                    local_frames,
                    contacts_enabled,
                    limits,
                },
            )?,
        };
        Ok(())
    }

    pub(super) fn bind_3d(self, world: &mut PhysicsWorld3d, bodies: [BodyHandle; 2]) -> Result<()> {
        let local_frames = [0, 1].map(|index| JointFrame3d {
            anchor: Vec3::from_array(self.local_anchors[index]),
            orientation: self.orientation(index),
        });
        let contacts_enabled = self.contacts_enabled;
        match self.motion {
            ConstraintMotion::Fixed => world.insert_fixed(
                bodies,
                FixedDesc3d {
                    local_frames,
                    contacts_enabled,
                },
            )?,
            ConstraintMotion::Slider { limits } => world.insert_slider(
                bodies,
                SliderDesc3d {
                    local_frames,
                    contacts_enabled,
                    limits,
                },
            )?,
        };
        Ok(())
    }
}

pub struct PhysicsConstraints<'a> {
    pub constraints: &'a [PhysicsConstraint],
    pub body_count: usize,
    pub is_3d: bool,
    pub hinge_count: usize,
}

impl Scene {
    pub fn physics_constraints(&self) -> Option<PhysicsConstraints<'_>> {
        let (constraints, hinge_count, body_count, is_3d) = match &self.geometry {
            Geometry::Physics2d(scene) => (
                scene.constraints.as_slice(),
                scene.joints.len(),
                scene.bodies.len(),
                false,
            ),
            Geometry::Physics3d(scene) => (
                scene.constraints.as_slice(),
                scene.joints.len(),
                scene.bodies.len(),
                true,
            ),
            _ => return None,
        };
        Some(PhysicsConstraints {
            constraints,
            hinge_count,
            body_count,
            is_3d,
        })
    }

    pub(crate) fn physics_constraints_mut(&mut self) -> Option<&mut Vec<PhysicsConstraint>> {
        match &mut self.geometry {
            Geometry::Physics2d(scene) => Some(&mut scene.constraints),
            Geometry::Physics3d(scene) => Some(&mut scene.constraints),
            _ => None,
        }
    }

    pub(crate) fn replace_physics_constraints(
        &mut self,
        constraints: Vec<PhysicsConstraint>,
    ) -> Result<Vec<PhysicsConstraint>> {
        let current = self
            .physics_constraints_mut()
            .context("scene has no physics bodies")?;
        let previous = mem::replace(current, constraints);
        if let Err(error) = self.validate() {
            *self
                .physics_constraints_mut()
                .expect("physics geometry was retained") = previous;
            return Err(error);
        }
        Ok(previous)
    }
}
