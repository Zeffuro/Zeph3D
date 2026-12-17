use std::ops::RangeInclusive;

use anyhow::{Result, ensure};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{
    CharacterScene, CharacterSettings, Entity, MovementBasis, facing_yaw, heading_direction,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterFacing {
    Fixed,
    Movement,
    SmoothMovement,
    CameraYaw,
}

impl CharacterFacing {
    pub(super) fn uses_actor_heading(self) -> bool {
        matches!(self, Self::SmoothMovement | Self::CameraYaw)
    }
}

pub(super) fn default_speed() -> f32 {
    CharacterSettings::DEFAULT_TURN_SPEED
}

pub(super) fn is_default_speed(value: &f32) -> bool {
    *value == default_speed()
}

impl CharacterSettings {
    pub(crate) fn validate_camera_mount(
        &self,
        scene: &crate::EntityScene,
        mount: &str,
    ) -> Result<()> {
        let parents = scene
            .entities
            .iter()
            .map(|entity| (entity.id.as_str(), entity.parent.as_deref()))
            .collect::<std::collections::HashMap<_, _>>();
        let mut current = mount;
        for _ in 0..=parents.len() {
            ensure!(
                current != self.actor,
                "A strafing character cannot drive the rotation of its own Play camera. Mount the camera outside the character hierarchy."
            );
            let Some(Some(parent)) = parents.get(current) else {
                break;
            };
            current = parent;
        }
        Ok(())
    }

    pub const DEFAULT_TURN_SPEED: f32 = 540.0;
    pub const TURN_SPEED_RANGE: RangeInclusive<f32> = 1.0..=3600.0;

    pub fn resolved_facing(&self) -> CharacterFacing {
        self.facing.unwrap_or(if self.locomotion.is_some() {
            CharacterFacing::Movement
        } else {
            CharacterFacing::Fixed
        })
    }

    pub(super) fn validate_facing(&self, actor: &Entity) -> Result<()> {
        ensure!(
            Self::TURN_SPEED_RANGE.contains(&self.turn_speed_degrees_per_second),
            "character turn speed must be between 1 and 3600 degrees per second"
        );
        if self.extracts_root_yaw()
            || self.resolved_movement_basis() == MovementBasis::ActorHeading
            || self.resolved_facing().uses_actor_heading()
        {
            ensure!(
                (actor.transform.local().rotation * Vec3::NEG_Z)
                    .with_y(0.0)
                    .length_squared()
                    > 1e-8,
                "root yaw, actor-relative movement and character steering require a horizontal actor heading"
            );
        }
        Ok(())
    }
}

impl CharacterScene {
    pub(super) fn steer(&mut self, movement: Vec3, camera_heading: Option<Vec3>) -> Option<Quat> {
        self.facing = match self.facing_mode {
            CharacterFacing::CameraYaw => camera_heading.unwrap_or_else(|| self.camera.facing()),
            CharacterFacing::SmoothMovement => turn_towards(
                self.facing,
                movement.try_normalize()?,
                self.turn_radians_per_tick,
            ),
            CharacterFacing::Fixed | CharacterFacing::Movement => movement.try_normalize()?,
        };
        (self.facing_mode != CharacterFacing::Fixed).then(|| self.facing_rotation())
    }

    pub(super) fn facing_rotation(&self) -> Quat {
        let yaw = self.heading_angle() - facing_yaw(heading_direction(self.authored_rotation));
        Quat::from_rotation_y(yaw) * self.authored_rotation
    }
}

fn turn_towards(current: Vec3, target: Vec3, limit: f32) -> Vec3 {
    let cross = current.cross(target).y;
    let dot = current.dot(target);
    // Choose the same side for half-turns despite signed zero or rounding in the camera basis.
    let delta = if dot < 0.0 && cross.abs() <= f32::EPSILON {
        std::f32::consts::PI
    } else {
        cross.atan2(dot)
    };
    if delta.abs() <= limit {
        target
    } else {
        (Quat::from_rotation_y(limit.copysign(delta)) * current).normalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_facing_crosses_the_yaw_seam_and_settles_without_overshoot() {
        let facing = |degrees: f32| Quat::from_rotation_y(degrees.to_radians()) * Vec3::NEG_Z;
        let limit = 3.0_f32.to_radians();
        for side in [-1.0, 1.0] {
            let target = facing(side * -178.0);
            let first = turn_towards(facing(side * 177.0), target, limit);
            assert!(first.abs_diff_eq(Vec3::Z, 1e-6));
            assert_eq!(turn_towards(first, target, limit), target);
        }
        for zero in [0.0, -0.0] {
            let first = turn_towards(Vec3::NEG_Z, Vec3::new(zero, 0.0, 1.0), limit);
            assert!(first.abs_diff_eq(facing(3.0), 1e-6));
        }
    }
}
