use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::fmt;

mod camera_obstruction;

pub use camera_obstruction::{CameraClearance, CameraRaise};

const MAX_PITCH: f32 = 89.0_f32.to_radians();
pub const MAX_CAMERA_SHOT_TICKS: u16 = 600;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CharacterError {
    Setting(&'static str),
    CameraInput,
    Checkpoint,
}

impl fmt::Display for CharacterError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setting(field) => write!(out, "invalid character setting: {field}"),
            Self::CameraInput => write!(out, "invalid camera target, orbit, or time step"),
            Self::Checkpoint => write!(
                out,
                "checkpoint must be finite and at or above the kill plane"
            ),
        }
    }
}

impl std::error::Error for CharacterError {}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraObstruction {
    #[default]
    PullIn,
    RaiseCamera,
}

impl CameraObstruction {
    pub fn is_pull_in(&self) -> bool {
        *self == Self::PullIn
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraPerspective {
    #[default]
    ThirdPerson,
    FirstPerson,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraLook {
    pub perspective: CameraPerspective,
    pub sensitivity: f32,
    pub pitch_limits: [f32; 2],
    pub pivot_offset: [f32; 2],
    pub shoulder_offset: f32,
    pub follow_damping: f32,
    pub avoid_obstacles: bool,
    pub capture_on_drag: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto_capture: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interpolate_movement: bool,
}

impl Default for CameraLook {
    fn default() -> Self {
        Self {
            perspective: CameraPerspective::ThirdPerson,
            sensitivity: 1.0,
            pitch_limits: [-MAX_PITCH, MAX_PITCH],
            pivot_offset: [0.0; 2],
            shoulder_offset: 0.0,
            follow_damping: 0.0,
            avoid_obstacles: true,
            capture_on_drag: true,
            auto_capture: false,
            interpolate_movement: false,
        }
    }
}

impl CameraLook {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraRigConfig {
    pub distance: f32,
    pub target_height: f32,
    pub pitch: f32,
    pub yaw: f32,
    #[serde(skip_serializing_if = "no_auto_orbit")]
    pub auto_orbit_degrees_per_second: f32,
    pub collision_radius: f32,
    pub return_damping: f32,
    #[serde(skip_serializing_if = "CameraObstruction::is_pull_in")]
    pub obstruction: CameraObstruction,
    #[serde(skip_serializing_if = "CameraLook::is_default")]
    pub look: CameraLook,
}

impl Default for CameraRigConfig {
    fn default() -> Self {
        Self {
            distance: 4.5,
            target_height: 1.4,
            pitch: 0.3,
            yaw: 0.0,
            auto_orbit_degrees_per_second: 0.0,
            collision_radius: 0.25,
            return_damping: 10.0,
            obstruction: CameraObstruction::default(),
            look: CameraLook::default(),
        }
    }
}

impl CameraRigConfig {
    pub fn validate(self) -> Result<(), CharacterError> {
        setting("distance", self.distance.is_finite() && self.distance > 0.0)?;
        setting(
            "target_height",
            self.target_height.is_finite() && self.target_height >= 0.0,
        )?;
        let [min_pitch, max_pitch] = self.look.pitch_limits;
        setting(
            "pitch_limits",
            (-MAX_PITCH..=MAX_PITCH).contains(&min_pitch)
                && (min_pitch..=MAX_PITCH).contains(&max_pitch),
        )?;
        setting("pitch", (min_pitch..=max_pitch).contains(&self.pitch))?;
        setting("yaw", self.yaw.is_finite())?;
        setting(
            "sensitivity",
            (0.01..=100.0).contains(&self.look.sensitivity),
        )?;
        setting("shoulder_offset", self.look.shoulder_offset.is_finite())?;
        setting(
            "follow_damping",
            (0.0..=100.0).contains(&self.look.follow_damping),
        )?;
        setting(
            "pivot_offset",
            self.look.pivot_offset.into_iter().all(f32::is_finite),
        )?;
        setting(
            "auto_orbit_degrees_per_second",
            (-360.0..=360.0).contains(&self.auto_orbit_degrees_per_second),
        )?;
        setting(
            "collision_radius",
            self.collision_radius.is_finite() && self.collision_radius > 0.0,
        )?;
        setting(
            "return_damping",
            self.return_damping.is_finite() && self.return_damping > 0.0,
        )
    }

    fn view_distance(self) -> f32 {
        match self.look.perspective {
            CameraPerspective::FirstPerson => 0.0,
            CameraPerspective::ThirdPerson => self.distance,
        }
    }

    fn pivot(self, feet: Vec3, yaw: f32) -> Vec3 {
        let eye = feet + Vec3::Y * self.target_height;
        let [mut right, forward] = self.look.pivot_offset;
        if self.look.perspective == CameraPerspective::ThirdPerson {
            right += self.look.shoulder_offset;
        }
        let (sin, cos) = yaw.sin_cos();
        eye + Vec3::new(cos, 0.0, sin) * right + Vec3::new(sin, 0.0, -cos) * forward
    }
}

fn no_auto_orbit(speed: &f32) -> bool {
    *speed == 0.0
}

fn setting(field: &'static str, valid: bool) -> Result<(), CharacterError> {
    if valid {
        Ok(())
    } else {
        Err(CharacterError::Setting(field))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraCast {
    pub origin: Vec3,
    pub direction: Vec3,
    pub distance: f32,
    pub radius: f32,
}

#[derive(Debug, PartialEq)]
pub enum CameraStepError<E> {
    Input(CharacterError),
    Cast(E),
    ObstructionDistance,
}

impl<E: fmt::Display> fmt::Display for CameraStepError<E> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(error) => error.fmt(out),
            Self::Cast(error) => write!(out, "camera sphere cast failed: {error}"),
            Self::ObstructionDistance => {
                write!(out, "camera sphere cast returned an invalid distance")
            }
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for CameraStepError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(error) => Some(error),
            Self::Cast(error) => Some(error),
            Self::ObstructionDistance => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraRig {
    config: CameraRigConfig,
    target: Vec3,
    eye: Vec3,
    distance: f32,
    obstructed: bool,
    yaw: f32,
    pitch: f32,
    requested_pitch: f32,
    raise: CameraRaise,
}

impl CameraRig {
    pub fn new(config: CameraRigConfig, feet: Vec3) -> Result<Self, CharacterError> {
        config.validate()?;
        let yaw = wrap_yaw(config.yaw);
        let target = config.pivot(feet, yaw);
        let distance = config.view_distance();
        let eye = target + camera_direction(yaw, config.pitch) * distance;
        if !eye.is_finite() {
            return Err(CharacterError::CameraInput);
        }
        Ok(Self {
            config,
            target,
            eye,
            distance,
            obstructed: false,
            yaw,
            pitch: config.pitch,
            requested_pitch: config.pitch,
            raise: CameraRaise::default(),
        })
    }

    pub fn config(&self) -> CameraRigConfig {
        self.config
    }

    pub fn target(&self) -> Vec3 {
        self.target
    }

    pub fn eye(&self) -> Vec3 {
        self.eye
    }

    pub fn distance(&self) -> f32 {
        self.distance
    }

    pub fn obstructed(&self) -> bool {
        self.obstructed
    }

    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    pub fn facing(&self) -> Vec3 {
        let (sin, cos) = self.yaw.sin_cos();
        Vec3::new(sin, 0.0, -cos)
    }

    /// Direction from the target toward the camera, including at zero clearance.
    pub fn direction(&self) -> Vec3 {
        camera_direction(self.yaw, self.pitch)
    }

    /// Orbit deltas are in radians. A cast hit gives the nearest reachable distance.
    pub fn step<E>(
        &mut self,
        feet: Vec3,
        mut orbit: Vec2,
        dt: f32,
        cast: impl FnMut(CameraCast) -> Result<Option<f32>, E>,
    ) -> Result<(), CameraStepError<E>> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(CameraStepError::Input(CharacterError::CameraInput));
        }
        orbit *= self.config.look.sensitivity;
        if self.config.look.perspective == CameraPerspective::ThirdPerson
            && self.config.auto_orbit_degrees_per_second != 0.0
        {
            let degrees = f64::from(self.config.auto_orbit_degrees_per_second) * f64::from(dt);
            orbit.x += (degrees % 360.0).to_radians() as f32;
        }
        let return_fraction = -(-dt * self.config.return_damping).exp_m1();
        let follow_damping = self.config.look.follow_damping;
        let follow_fraction = if follow_damping > 0.0
            && self.config.look.perspective == CameraPerspective::ThirdPerson
        {
            -(-dt * follow_damping).exp_m1()
        } else {
            1.0
        };
        self.update(feet, orbit, return_fraction, follow_fraction, cast)
    }

    pub fn snap<E>(
        &mut self,
        feet: Vec3,
        cast: impl FnMut(CameraCast) -> Result<Option<f32>, E>,
    ) -> Result<(), CameraStepError<E>> {
        self.update(feet, Vec2::ZERO, 1.0, 1.0, cast)
    }

    pub fn set_distance<E>(
        &mut self,
        distance: f32,
        feet: Vec3,
        cast: impl FnMut(CameraCast) -> Result<Option<f32>, E>,
    ) -> Result<(), CameraStepError<E>> {
        let mut next = *self;
        next.config.distance = distance;
        next.config.validate().map_err(CameraStepError::Input)?;
        next.snap(feet, cast)?;
        *self = next;
        Ok(())
    }

    fn update<E>(
        &mut self,
        feet: Vec3,
        orbit: Vec2,
        return_fraction: f32,
        follow_fraction: f32,
        mut cast: impl FnMut(CameraCast) -> Result<Option<f32>, E>,
    ) -> Result<(), CameraStepError<E>> {
        if !feet.is_finite() || !orbit.is_finite() {
            return Err(CameraStepError::Input(CharacterError::CameraInput));
        }
        let yaw = wrap_yaw(self.yaw + wrap_yaw(orbit.x));
        let pivot = self.config.pivot(feet, yaw);
        let target = if follow_fraction < 1.0 {
            self.target.lerp(pivot, follow_fraction)
        } else {
            pivot
        };
        if !target.is_finite() {
            return Err(CameraStepError::Input(CharacterError::CameraInput));
        }
        let [min_pitch, max_pitch] = self.config.look.pitch_limits;
        let pitch = (self.requested_pitch + orbit.y).clamp(min_pitch, max_pitch);
        let base = self.cast_clearance(target, yaw, pitch, &mut cast)?;
        let mut raise = self.raise;
        let desired = self.config.view_distance();
        let resolved = if self.config.obstruction == CameraObstruction::RaiseCamera {
            raise.resolve(base, desired, return_fraction, |pitch| {
                self.cast_clearance(target, yaw, pitch.min(max_pitch), &mut cast)
            })?
        } else {
            base
        };
        let reachable = resolved.distance;
        let distance = if reachable <= self.distance || return_fraction == 1.0 {
            reachable
        } else {
            self.distance + (reachable - self.distance) * return_fraction
        };
        let eye = target + resolved.direction * distance;
        if !eye.is_finite() {
            return Err(CameraStepError::Input(CharacterError::CameraInput));
        }
        self.target = target;
        self.eye = eye;
        self.distance = distance;
        self.obstructed = base.distance.min(reachable) < desired;
        self.yaw = yaw;
        self.pitch = resolved.pitch;
        self.requested_pitch = pitch;
        self.raise = raise;
        Ok(())
    }

    fn cast_clearance<E>(
        &self,
        target: Vec3,
        yaw: f32,
        pitch: f32,
        cast: &mut impl FnMut(CameraCast) -> Result<Option<f32>, E>,
    ) -> Result<CameraClearance, CameraStepError<E>> {
        let direction = camera_direction(yaw, pitch);
        let desired = self.config.view_distance();
        let distance = if self.config.look.avoid_obstacles && desired > 0.0 {
            cast(CameraCast {
                origin: target,
                direction,
                distance: desired,
                radius: self.config.collision_radius,
            })
            .map_err(CameraStepError::Cast)?
            .unwrap_or(desired)
        } else {
            desired
        };
        if !(0.0..=desired).contains(&distance) {
            return Err(CameraStepError::ObstructionDistance);
        }
        Ok(CameraClearance {
            direction,
            pitch,
            distance,
        })
    }
}

fn wrap_yaw(yaw: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let wrapped = yaw % TAU;
    if wrapped > PI {
        wrapped - TAU
    } else if wrapped < -PI {
        wrapped + TAU
    } else {
        wrapped
    }
}

fn camera_direction(yaw: f32, pitch: f32) -> Vec3 {
    let (yaw_sin, yaw_cos) = yaw.sin_cos();
    let (pitch_sin, pitch_cos) = pitch.sin_cos();
    Vec3::new(-yaw_sin * pitch_cos, pitch_sin, yaw_cos * pitch_cos)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct InteractionConfig {
    pub range: f32,
    pub min_facing_dot: Option<f32>,
}

impl Default for InteractionConfig {
    fn default() -> Self {
        Self {
            range: 2.5,
            min_facing_dot: None,
        }
    }
}

impl InteractionConfig {
    pub fn validate(self) -> Result<(), CharacterError> {
        setting("range", self.range.is_finite() && self.range > 0.0)?;
        setting(
            "min_facing_dot",
            self.min_facing_dot
                .is_none_or(|dot| (-1.0..=1.0).contains(&dot)),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InteractionCandidate<Id> {
    pub id: Id,
    pub position: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interaction {
    config: InteractionConfig,
}

impl Interaction {
    pub fn new(config: InteractionConfig) -> Result<Self, CharacterError> {
        config.validate()?;
        Ok(Self { config })
    }

    pub fn config(&self) -> InteractionConfig {
        self.config
    }

    pub fn request<Id: Copy + Ord, E>(
        &self,
        pressed: bool,
        origin: Vec3,
        facing: Vec3,
        candidates: impl IntoIterator<Item = InteractionCandidate<Id>>,
        mut visible: impl FnMut(Vec3, InteractionCandidate<Id>) -> Result<bool, E>,
    ) -> Result<Option<Id>, E> {
        if !pressed || !origin.is_finite() {
            return Ok(None);
        }
        let facing_gate = if let Some(min_dot) = self.config.min_facing_dot {
            let Some(facing) = facing.as_dvec3().try_normalize() else {
                return Ok(None);
            };
            Some((facing, f64::from(min_dot)))
        } else {
            None
        };
        let range_squared = f64::from(self.config.range).powi(2);
        let mut nearest = None;
        for candidate in candidates {
            let offset = candidate.position.as_dvec3() - origin.as_dvec3();
            let distance_squared = offset.length_squared();
            let key = (distance_squared, candidate.id);
            if !distance_squared.is_finite()
                || distance_squared > range_squared
                || nearest.is_some_and(|best| key >= best)
            {
                continue;
            }
            if let Some((facing, min_dot)) = facing_gate
                && distance_squared > 0.0
                && facing.dot(offset) < min_dot * distance_squared.sqrt()
            {
                continue;
            }
            if visible(origin, candidate)? {
                nearest = Some(key);
            }
        }
        Ok(nearest.map(|(_, id)| id))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RespawnConfig {
    pub kill_plane: f32,
}

impl Default for RespawnConfig {
    fn default() -> Self {
        Self { kill_plane: -12.0 }
    }
}

impl RespawnConfig {
    pub fn validate(self) -> Result<(), CharacterError> {
        setting("kill_plane", self.kill_plane.is_finite())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Respawn {
    config: RespawnConfig,
    checkpoint: Vec3,
}

impl Respawn {
    pub fn new(config: RespawnConfig, spawn: Vec3) -> Result<Self, CharacterError> {
        config.validate()?;
        let mut respawn = Self {
            config,
            checkpoint: spawn,
        };
        respawn.set_checkpoint(spawn)?;
        Ok(respawn)
    }

    pub fn config(&self) -> RespawnConfig {
        self.config
    }

    pub fn checkpoint(&self) -> Vec3 {
        self.checkpoint
    }

    pub fn set_checkpoint(&mut self, position: Vec3) -> Result<(), CharacterError> {
        if !position.is_finite() || position.y < self.config.kill_plane {
            return Err(CharacterError::Checkpoint);
        }
        self.checkpoint = position;
        Ok(())
    }

    pub fn destination(&self, position: Vec3, requested: bool) -> Option<Vec3> {
        (requested || !position.is_finite() || position.y < self.config.kill_plane)
            .then_some(self.checkpoint)
    }
}

#[cfg(test)]
mod tests;
