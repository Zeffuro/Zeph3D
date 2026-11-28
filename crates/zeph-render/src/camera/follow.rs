use anyhow::{Context, Result, ensure};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{EditorCamera, MAX_DISTANCE, SceneCamera};
use crate::Scene;

pub(crate) type RigidPose = (Vec3, Quat);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraOffsetSpace {
    #[default]
    World,
    Target,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraFollow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_at: Option<String>,
    pub offset: [f32; 3],
    pub offset_space: CameraOffsetSpace,
    pub position_damping: f32,
    pub aim_damping: f32,
    pub teleport_distance: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collision: Option<CameraFollowCollision>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraFollowCollision {
    pub radius: f32,
    pub pivot_height: f32,
    pub recovery_damping: f32,
}

impl Default for CameraFollowCollision {
    fn default() -> Self {
        Self {
            radius: 0.3,
            pivot_height: 1.0,
            recovery_damping: 0.25,
        }
    }
}

impl CameraFollowCollision {
    pub const MIN_RADIUS: f32 = 0.01;
    pub const MAX_RADIUS: f32 = 10.0;
    pub const MAX_PIVOT_HEIGHT: f32 = 100.0;

    pub(crate) fn constrain(
        self,
        camera: EditorCamera,
        target: Vec3,
        cast: impl FnOnce(Vec3, Vec3, f32) -> Option<f32>,
    ) -> Result<EditorCamera> {
        let desired = Vec3::from_array(camera.eye());
        let eye = clear_eye(desired, Some((self, target)), &mut 0.0, 1.0, cast);
        if eye == desired {
            Ok(camera)
        } else {
            camera.with_mount_pose(eye, camera.rotation())
        }
    }
}

impl Default for CameraFollow {
    fn default() -> Self {
        Self {
            follow: None,
            look_at: None,
            offset: [0.0, 2.0, 6.0],
            offset_space: CameraOffsetSpace::World,
            position_damping: 0.18,
            aim_damping: 0.12,
            teleport_distance: 12.0,
            collision: None,
        }
    }
}

impl CameraFollow {
    pub const MAX_DAMPING: f32 = 30.0;

    pub(crate) fn validate(&self, scene: &Scene, view: &SceneCamera) -> Result<()> {
        let scene = scene
            .entities()
            .context("Camera targets require an authored entity scene")?;
        self.validate_targets(scene, view)?;
        ensure!(
            self.follow.is_some() || self.look_at.is_some(),
            "Choose a Follow or Look At target"
        );
        ensure!(
            self.offset
                .into_iter()
                .all(|value| value.abs() <= MAX_DISTANCE)
                && (0.0..=MAX_DISTANCE).contains(&self.teleport_distance),
            "Invalid camera offset or teleport distance"
        );
        ensure!(
            [self.position_damping, self.aim_damping]
                .into_iter()
                .all(|value| (0.0..=Self::MAX_DAMPING).contains(&value)),
            "Camera damping must be between 0 and {} seconds",
            Self::MAX_DAMPING
        );
        if let Some(collision) = self.collision {
            ensure!(
                self.follow.is_some(),
                "Camera collision requires a Follow target"
            );
            ensure!(
                (CameraFollowCollision::MIN_RADIUS..=CameraFollowCollision::MAX_RADIUS)
                    .contains(&collision.radius)
                    && collision.pivot_height.abs() <= CameraFollowCollision::MAX_PIVOT_HEIGHT
                    && (0.0..=Self::MAX_DAMPING).contains(&collision.recovery_damping),
                "Camera collision radius, pivot height or recovery damping is outside its supported range"
            );
        }
        Ok(())
    }

    pub(crate) fn validate_targets(
        &self,
        scene: &crate::EntityScene,
        view: &SceneCamera,
    ) -> Result<()> {
        for id in self.follow.iter().chain(&self.look_at) {
            ensure!(
                view.attached_to.as_ref() != Some(id)
                    && scene.entities.iter().any(|entity| &entity.id == id),
                "Camera {:?} references a missing target or its own mount {id:?}",
                view.name
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FollowSample {
    previous: RigidPose,
    current: RigidPose,
    free_eye: Vec3,
    pull_in: f32,
    follow: Option<Vec3>,
    aim: Option<Vec3>,
    cut: u64,
}

impl FollowSample {
    pub(crate) fn new(
        base: EditorCamera,
        settings: &CameraFollow,
        follow: Option<RigidPose>,
        aim: Option<RigidPose>,
        cast: impl FnOnce(Vec3, Vec3, f32) -> Option<f32>,
    ) -> Self {
        let free_eye = desired_eye(base, settings, follow);
        let mut pull_in = 0.0;
        let eye = clear_eye(
            free_eye,
            settings.collision.zip(follow.map(|pose| pose.0)),
            &mut pull_in,
            1.0,
            cast,
        );
        let rotation = aim.map_or_else(
            || base.rotation(),
            |(target, _)| aimed_at(eye, target, base.rotation()),
        );
        Self {
            previous: (eye, rotation),
            current: (eye, rotation),
            free_eye,
            pull_in,
            follow: follow.map(|(position, _)| position),
            aim: aim.map(|(position, _)| position),
            cut: 0,
        }
    }

    pub(crate) fn step(
        &mut self,
        base: EditorCamera,
        settings: &CameraFollow,
        follow: Option<RigidPose>,
        aim: Option<RigidPose>,
        dt: f32,
        cast: impl FnOnce(Vec3, Vec3, f32) -> Option<f32>,
    ) {
        let follow_position = follow.map(|(position, _)| position);
        let aim_position = aim.map(|(position, _)| position);
        let jump_eye = discontinuity(self.follow, follow_position, settings.teleport_distance);
        let jump_aim =
            jump_eye || discontinuity(self.aim, aim_position, settings.teleport_distance);
        if jump_aim {
            self.cut = self.cut.saturating_add(1);
        }
        self.follow = follow_position;
        self.aim = aim_position;
        let rotation = self.current.1;
        let desired = desired_eye(base, settings, follow);
        self.free_eye = if jump_eye || follow.is_none() {
            desired
        } else {
            self.free_eye
                .lerp(desired, weight(settings.position_damping, dt))
        };
        let was_pulled_in = self.pull_in;
        let recovery = settings.collision.map_or(1.0, |collision| {
            if jump_eye {
                1.0
            } else {
                weight(collision.recovery_damping, dt)
            }
        });
        let eye = clear_eye(
            self.free_eye,
            settings.collision.zip(follow_position),
            &mut self.pull_in,
            recovery,
            cast,
        );
        let retract = self.pull_in > was_pulled_in;
        let rotation = if let Some((target, _)) = aim {
            let desired = aimed_at(eye, target, rotation);
            if jump_aim {
                desired
            } else {
                rotation
                    .slerp(desired, weight(settings.aim_damping, dt))
                    .normalize()
            }
        } else {
            base.rotation()
        };
        self.previous = (
            if jump_eye || retract {
                eye
            } else {
                self.current.0
            },
            if jump_aim { rotation } else { self.current.1 },
        );
        self.current = (eye, rotation);
    }

    pub(crate) fn sampled(&self, base: EditorCamera, alpha: f32) -> Result<EditorCamera> {
        let (eye, rotation) = if alpha >= 1.0 {
            self.current
        } else {
            (
                self.previous.0.lerp(self.current.0, alpha),
                self.previous.1.slerp(self.current.1, alpha).normalize(),
            )
        };
        base.with_mount_pose(eye, rotation)
    }

    pub(crate) fn camera(&self, base: EditorCamera) -> Result<EditorCamera> {
        self.sampled(base, 1.0)
    }

    pub(crate) fn cut(&self) -> u64 {
        self.cut
    }
}

fn clear_eye(
    desired: Vec3,
    collision: Option<(CameraFollowCollision, Vec3)>,
    pull_in: &mut f32,
    recovery: f32,
    cast: impl FnOnce(Vec3, Vec3, f32) -> Option<f32>,
) -> Vec3 {
    let Some((settings, follow)) = collision else {
        *pull_in = 0.0;
        return desired;
    };
    let pivot = follow + Vec3::Y * settings.pivot_height;
    let delta = desired - pivot;
    let distance = delta.length();
    if distance <= 1.0e-5 {
        *pull_in = 0.0;
        return desired;
    }
    let needed = cast(pivot, delta, settings.radius).map_or(0.0, |fraction| {
        (distance * (1.0 - fraction) + 0.02).min(distance)
    });
    *pull_in = if needed >= *pull_in {
        needed
    } else {
        *pull_in + (needed - *pull_in) * recovery
    };
    desired - delta * (*pull_in / distance).min(1.0)
}

fn desired_eye(base: EditorCamera, settings: &CameraFollow, follow: Option<RigidPose>) -> Vec3 {
    let Some((position, rotation)) = follow else {
        return Vec3::from_array(base.eye());
    };
    let offset = Vec3::from_array(settings.offset);
    let eye = position
        + match settings.offset_space {
            CameraOffsetSpace::World => offset,
            CameraOffsetSpace::Target => rotation * offset,
        };
    if eye.is_finite() && eye.abs().max_element() <= MAX_DISTANCE {
        eye
    } else {
        Vec3::from_array(base.eye())
    }
}

fn aimed_at(eye: Vec3, target: Vec3, fallback: Quat) -> Quat {
    let Some(back) = (eye - target).try_normalize() else {
        return fallback;
    };
    let right = Vec3::Y
        .cross(back)
        .try_normalize()
        .or_else(|| {
            let hint = fallback * Vec3::X;
            (hint - back * hint.dot(back)).try_normalize()
        })
        .unwrap_or(Vec3::X);
    Quat::from_mat3(&Mat3::from_cols(right, back.cross(right), back)).normalize()
}

fn discontinuity(before: Option<Vec3>, after: Option<Vec3>, distance: f32) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => distance > 0.0 && before.distance(after) >= distance,
        (None, None) => false,
        _ => true,
    }
}

fn weight(damping: f32, dt: f32) -> f32 {
    if damping == 0.0 {
        1.0
    } else {
        -(-dt / damping).exp_m1()
    }
}
