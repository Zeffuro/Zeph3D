use serde::{Deserialize, Serialize};

use super::{CONTACT_EPSILON, Vector};
use crate::PhysicsError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MotorShape3d {
    #[default]
    Capsule,
    /// An upright, world-aligned box with full dimensions along X and Z.
    Box { width: f32, depth: f32 },
}

impl MotorShape3d {
    fn is_capsule(&self) -> bool {
        matches!(self, Self::Capsule)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MotorConfig3d {
    #[serde(skip_serializing_if = "MotorShape3d::is_capsule")]
    pub shape: MotorShape3d,
    pub radius: f32,
    /// Full height of the upright shape, including rounded ends for a capsule.
    pub height: f32,
    pub speed: f32,
    #[serde(skip_serializing_if = "jump_is_enabled")]
    pub jump_enabled: bool,
    pub jump_speed: f32,
    /// Downward acceleration in world units per second squared.
    pub gravity: f32,
    /// Maximum walkable incline in radians.
    pub max_slope_angle: f32,
    /// Maximum automatic rise. Zero disables stair stepping.
    pub step_height: f32,
    /// Additional horizontal room to check past the front of a step.
    pub step_min_width: f32,
    pub ground_snap: f32,
    pub skin: f32,
    #[serde(skip_serializing_if = "is_full_collision_mask")]
    pub collision_mask: u32,
}

fn is_full_collision_mask(mask: &u32) -> bool {
    *mask == u32::MAX
}

fn jump_is_enabled(enabled: &bool) -> bool {
    *enabled
}

impl Default for MotorConfig3d {
    fn default() -> Self {
        Self {
            shape: MotorShape3d::Capsule,
            radius: 0.35,
            height: 1.7,
            speed: 5.0,
            jump_enabled: true,
            jump_speed: 6.0,
            gravity: 19.62,
            max_slope_angle: std::f32::consts::FRAC_PI_4,
            step_height: 0.32,
            step_min_width: 0.2,
            ground_snap: 0.18,
            skin: 0.02,
            collision_mask: u32::MAX,
        }
    }
}

impl MotorConfig3d {
    pub fn validate(self) -> Result<(), PhysicsError> {
        let distances = [
            self.radius,
            self.height,
            self.speed,
            self.jump_speed,
            self.gravity,
            self.step_height,
            self.step_min_width,
            self.ground_snap,
            self.skin,
        ];
        if distances
            .into_iter()
            .any(|value| value < 0.0 || !(value * value).is_finite())
            || !self.query_reach().powi(2).is_finite()
            || !self.valid_shape()
            || self.skin < CONTACT_EPSILON
            || !(0.0..std::f32::consts::FRAC_PI_2).contains(&self.max_slope_angle)
        {
            return Err(PhysicsError::InvalidMotorConfig);
        }
        Ok(())
    }

    fn valid_shape(self) -> bool {
        match self.shape {
            MotorShape3d::Capsule => self.radius > self.skin && self.height * 0.5 >= self.radius,
            MotorShape3d::Box { width, depth } => [width, self.height, depth]
                .into_iter()
                .all(|extent| extent * 0.5 > self.skin && (extent * extent).is_finite()),
        }
    }

    pub(super) fn query_reach(self) -> f32 {
        let reach = self.height + self.ground_snap + self.step_height + self.step_min_width;
        match self.shape {
            MotorShape3d::Capsule => reach,
            MotorShape3d::Box { width, depth } => reach + width.max(depth),
        }
    }

    pub(super) fn planar_extent(self, axis: Vector) -> f32 {
        match self.shape {
            MotorShape3d::Capsule => self.radius,
            MotorShape3d::Box { width, depth } => {
                0.5 * (axis.x.abs() * width + axis.z.abs() * depth)
            }
        }
    }
}
