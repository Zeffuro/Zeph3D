use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, SkinAsset};
use zeph_physics::MotorState3d;

use crate::{Entity, EntityScene, EntityVisual, Project};

use super::FootPlacementSettings;

const MIN_WALK_SPEED: f32 = 0.04;
const TRANSITION_SECONDS: f32 = 0.12;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocomotionSettings {
    pub visual: String,
    pub idle: String,
    pub walk: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fall: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foot_placement: Option<Box<FootPlacementSettings>>,
}

struct LocomotionClips {
    idle: usize,
    walk: usize,
    jump: Option<usize>,
    fall: Option<usize>,
}

impl LocomotionSettings {
    pub(crate) fn asset<'a>(&self, scene: &'a EntityScene, actor: &'a str) -> Result<&'a AssetId> {
        let valid_name = |name: &str| {
            !name.trim().is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
        };
        ensure!(
            self.idle != self.walk && valid_name(&self.idle) && valid_name(&self.walk),
            "character locomotion needs distinct named Idle and Walk clips"
        );
        for (state, name) in [("Jump", &self.jump), ("Fall", &self.fall)] {
            if let Some(name) = name {
                ensure!(
                    valid_name(name),
                    "character locomotion needs a named {state} clip"
                );
            }
        }
        scene
            .locomotion_visual_candidates(actor)
            .find(|entity| entity.id == self.visual)
            .and_then(Entity::skin_id)
            .with_context(|| {
                format!(
                    "locomotion visual {:?} must be the actor or a descendant with its own skinned visual and no animation markers",
                    self.visual
                )
            })
    }

    pub(crate) fn validate_skin(&self, asset: &SkinAsset) -> Result<()> {
        self.clips(asset).map(|_| ())
    }

    fn clips(&self, asset: &SkinAsset) -> Result<LocomotionClips> {
        let index = |name: &str| -> Result<usize> {
            let mut matches =
                (0..asset.clips().len()).filter(|&index| asset.clip_name(index) == Some(name));
            let index = matches.next().with_context(|| {
                format!("locomotion clip {name:?} is missing from the selected visual")
            })?;
            ensure!(
                matches.next().is_none(),
                "locomotion clip {name:?} has more than one match in the selected visual"
            );
            Ok(index)
        };
        Ok(LocomotionClips {
            idle: index(&self.idle)?,
            walk: index(&self.walk)?,
            jump: self.jump.as_deref().map(index).transpose()?,
            fall: self.fall.as_deref().map(index).transpose()?,
        })
    }
}

impl EntityScene {
    pub fn locomotion_visual_candidates<'a>(
        &'a self,
        actor: &'a str,
    ) -> impl Iterator<Item = &'a Entity> {
        self.skinned_character_branch(actor, |_| false).filter(|entity| {
            matches!(&entity.visual, Some(EntityVisual::Skinned { markers, .. }) if markers.is_empty())
                && !entity.components.has_animation_state_machine()
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LocomotionPose {
    pub idle: usize,
    pub walk: usize,
    pub idle_seconds: f32,
    pub walk_seconds: f32,
    pub walk_weight: f32,
    pub jump: Option<AirborneClipPose>,
    pub fall: Option<AirborneClipPose>,
}

#[derive(Clone, Copy)]
pub(crate) struct AirborneClipPose {
    pub clip: usize,
    pub seconds: f32,
    pub weight: f32,
}

#[derive(Debug, Serialize)]
pub struct AirborneClipSnapshot<'a> {
    pub clip: &'a str,
    pub seconds: f32,
    pub weight: f32,
}

#[derive(Debug, Serialize)]
pub struct LocomotionSnapshot<'a> {
    pub visual: &'a str,
    pub idle: &'a str,
    pub walk: &'a str,
    pub idle_seconds: f32,
    pub walk_seconds: f32,
    pub walk_weight: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump: Option<AirborneClipSnapshot<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fall: Option<AirborneClipSnapshot<'a>>,
}

struct ClipClock {
    index: usize,
    duration: f32,
    seconds: f32,
}

impl ClipClock {
    fn new(index: usize, duration: f32) -> Self {
        Self {
            index,
            duration,
            seconds: 0.0,
        }
    }

    fn advance_loop(&mut self, dt: f32) {
        self.seconds = (self.seconds + dt).rem_euclid(self.duration);
    }

    fn airborne_pose(&self, weight: f32) -> AirborneClipPose {
        AirborneClipPose {
            clip: self.index,
            seconds: self.seconds,
            weight,
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum AirbornePhase {
    #[default]
    Grounded,
    Rising,
    Falling,
}

#[derive(Default)]
struct AirborneLocomotion {
    jump: Option<ClipClock>,
    fall: Option<ClipClock>,
    phase: AirbornePhase,
    weights: [f32; 2],
    transition_from: [f32; 2],
    transition: f32,
}

impl AirborneLocomotion {
    fn new(jump: Option<ClipClock>, fall: Option<ClipClock>) -> Option<Self> {
        (jump.is_some() || fall.is_some()).then_some(Self {
            jump,
            fall,
            ..Self::default()
        })
    }

    fn weights_for_phase(&self, phase: AirbornePhase) -> [f32; 2] {
        match phase {
            AirbornePhase::Rising if self.jump.is_some() => [1.0, 0.0],
            AirbornePhase::Falling if self.fall.is_some() => [0.0, 1.0],
            _ => [0.0, 0.0],
        }
    }

    fn step(&mut self, motor: MotorState3d, dt: f32) {
        let phase = if motor.grounded || motor.auto_stepping {
            AirbornePhase::Grounded
        } else if self.phase == AirbornePhase::Falling
            || motor.hit_ceiling
            || motor.velocity.y <= 0.0
        {
            AirbornePhase::Falling
        } else {
            AirbornePhase::Rising
        };
        let target = self.weights_for_phase(phase);
        if target != self.weights_for_phase(self.phase) {
            self.transition_from = self.weights;
            self.transition = 0.0;
        }
        self.phase = phase;
        self.transition = (self.transition + dt / TRANSITION_SECONDS).min(1.0);
        self.weights = std::array::from_fn(|i| {
            self.transition_from[i] * (1.0 - self.transition) + target[i] * self.transition
        });
        self.weights[1] = self.weights[1].min(1.0 - self.weights[0]);

        if let Some(jump) = &mut self.jump {
            if self.weights[0] == 0.0 {
                jump.seconds = 0.0;
            } else if phase == AirbornePhase::Rising {
                jump.seconds = (jump.seconds + dt).min(jump.duration);
            }
        }
        if let Some(fall) = &mut self.fall {
            if self.weights[1] == 0.0 {
                fall.seconds = 0.0;
            } else {
                fall.advance_loop(dt);
            }
        }
    }

    fn reset(&mut self) {
        for clip in [&mut self.jump, &mut self.fall].into_iter().flatten() {
            clip.seconds = 0.0;
        }
        self.phase = AirbornePhase::Grounded;
        self.weights = [0.0; 2];
        self.transition_from = [0.0; 2];
        self.transition = 0.0;
    }
}

pub(super) struct Locomotion {
    settings: LocomotionSettings,
    idle: ClipClock,
    walk: ClipClock,
    walk_weight: f32,
    airborne: Option<AirborneLocomotion>,
}

impl Locomotion {
    pub(super) fn load(
        project: &Project,
        scene: &EntityScene,
        actor: &str,
        settings: &LocomotionSettings,
    ) -> Result<Self> {
        let id = settings.asset(scene, actor)?;
        let skin = project
            .animation_asset(id)
            .with_context(|| format!("missing cooked locomotion animation {id}"))?;
        let clips = settings.clips(skin)?;
        let clock = |index: usize| ClipClock::new(index, skin.clips()[index].duration);
        Ok(Self {
            settings: settings.clone(),
            idle: clock(clips.idle),
            walk: clock(clips.walk),
            walk_weight: 0.0,
            airborne: AirborneLocomotion::new(clips.jump.map(clock), clips.fall.map(clock)),
        })
    }

    pub(super) fn pose(&self) -> (&str, LocomotionPose) {
        let (jump, fall) = self.airborne_poses();
        (
            &self.settings.visual,
            LocomotionPose {
                idle: self.idle.index,
                walk: self.walk.index,
                idle_seconds: self.idle.seconds,
                walk_seconds: self.walk.seconds,
                walk_weight: self.walk_weight,
                jump,
                fall,
            },
        )
    }

    fn airborne_poses(&self) -> (Option<AirborneClipPose>, Option<AirborneClipPose>) {
        self.airborne.as_ref().map_or((None, None), |airborne| {
            let [jump_weight, fall_weight] = airborne.weights;
            (
                airborne
                    .jump
                    .as_ref()
                    .map(|clip| clip.airborne_pose(jump_weight)),
                airborne
                    .fall
                    .as_ref()
                    .map(|clip| clip.airborne_pose(fall_weight)),
            )
        })
    }

    pub(super) fn snapshot(&self) -> LocomotionSnapshot<'_> {
        let (jump, fall) = self.airborne_poses();
        fn snapshot_clip<'a>(
            name: Option<&'a str>,
            pose: Option<AirborneClipPose>,
        ) -> Option<AirborneClipSnapshot<'a>> {
            name.zip(pose).map(|(clip, pose)| AirborneClipSnapshot {
                clip,
                seconds: pose.seconds,
                weight: pose.weight,
            })
        }
        LocomotionSnapshot {
            visual: &self.settings.visual,
            idle: &self.settings.idle,
            walk: &self.settings.walk,
            idle_seconds: self.idle.seconds,
            walk_seconds: self.walk.seconds,
            walk_weight: self.walk_weight,
            jump: snapshot_clip(self.settings.jump.as_deref(), jump),
            fall: snapshot_clip(self.settings.fall.as_deref(), fall),
        }
    }

    pub(super) fn reset(&mut self) {
        self.idle.seconds = 0.0;
        self.walk.seconds = 0.0;
        self.walk_weight = 0.0;
        if let Some(airborne) = &mut self.airborne {
            airborne.reset();
        }
    }

    pub(super) fn step(&mut self, motor: MotorState3d, intent: Vec3, motor_speed: f32, dt: f32) {
        let speed = walking_delta(motor, intent, dt).map_or(0.0, |delta| delta.length() / dt);
        let weight_delta = dt / TRANSITION_SECONDS;
        self.idle.advance_loop(dt);
        if speed > 0.0 {
            let rate = (speed / motor_speed.max(MIN_WALK_SPEED)).clamp(0.25, 1.5);
            self.walk.advance_loop(dt * rate);
            self.walk_weight = (self.walk_weight + weight_delta).min(1.0);
        } else {
            self.walk_weight = (self.walk_weight - weight_delta).max(0.0);
            if self.walk_weight == 0.0 {
                self.walk.seconds = 0.0;
            }
        }
        if let Some(airborne) = &mut self.airborne {
            airborne.step(motor, dt);
        }
    }
}

fn walking_delta(motor: MotorState3d, intent: Vec3, dt: f32) -> Option<Vec2> {
    let direction = Vec2::new(intent.x, intent.z).try_normalize()?;
    let delta = motor.locomotion_delta;
    ((motor.grounded || motor.auto_stepping) && delta.dot(direction) > MIN_WALK_SPEED * dt)
        .then_some(delta)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example_motion(settings: LocomotionSettings) -> Locomotion {
        let jump = settings.jump.as_ref().map(|_| ClipClock::new(2, 0.03125));
        let fall = settings.fall.as_ref().map(|_| ClipClock::new(3, 0.0625));
        Locomotion {
            settings,
            idle: ClipClock::new(0, 1.0),
            walk: ClipClock::new(1, 0.5),
            walk_weight: 0.0,
            airborne: AirborneLocomotion::new(jump, fall),
        }
    }

    fn settings(jump: Option<&str>, fall: Option<&str>) -> LocomotionSettings {
        LocomotionSettings {
            visual: "visual".into(),
            idle: "Idle".into(),
            walk: "Walk".into(),
            jump: jump.map(str::to_owned),
            fall: fall.map(str::to_owned),
            foot_placement: None,
        }
    }

    fn motor(grounded: bool, vertical_speed: f32) -> MotorState3d {
        MotorState3d {
            grounded,
            velocity: Vec3::Y * vertical_speed,
            ..MotorState3d::default()
        }
    }

    #[test]
    fn locomotion_two_clip_settings_and_snapshot_keep_original_json() {
        let original = r#"{"visual":"visual","idle":"Idle","walk":"Walk"}"#;
        let settings: LocomotionSettings = serde_json::from_str(original).unwrap();
        assert_eq!(settings.jump, None);
        assert_eq!(settings.fall, None);
        assert_eq!(serde_json::to_string(&settings).unwrap(), original);

        let motion = example_motion(settings);
        assert_eq!(
            serde_json::to_string(&motion.snapshot()).unwrap(),
            r#"{"visual":"visual","idle":"Idle","walk":"Walk","idle_seconds":0.0,"walk_seconds":0.0,"walk_weight":0.0}"#,
        );
    }

    #[test]
    fn locomotion_rejects_invalid_optional_clip_names() {
        let scene = EntityScene::default();
        for (settings, state) in [
            (settings(Some(" "), None), "Jump"),
            (settings(None, Some("Fall\n")), "Fall"),
        ] {
            let error = settings.asset(&scene, "actor").unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("character locomotion needs a named {state} clip")
            );
        }
    }

    #[test]
    fn locomotion_crossfades_after_grounded_progress_and_resets_on_respawn() {
        let mut motion = example_motion(settings(None, None));
        let dt = 1.0 / 60.0;
        let walking = MotorState3d {
            grounded: true,
            locomotion_delta: Vec2::X * dt,
            ..MotorState3d::default()
        };
        motion.step(walking, Vec3::X, 2.0, dt);
        assert!((0.0..1.0).contains(&motion.pose().1.walk_weight));
        assert_eq!(motion.pose().1.walk_seconds, dt * 0.5);
        for _ in 0..8 {
            motion.step(walking, Vec3::X, 2.0, dt);
        }
        assert_eq!(motion.pose().1.walk_weight, 1.0);
        for state in [
            MotorState3d {
                grounded: false,
                ..walking
            },
            MotorState3d {
                locomotion_delta: Vec2::Y * 0.0001,
                velocity: Vec3::X,
                ..walking
            },
        ] {
            for _ in 0..10 {
                motion.step(state, Vec3::X, 2.0, dt);
            }
            assert_eq!(motion.pose().1.walk_weight, 0.0);
            assert_eq!(motion.pose().1.walk_seconds, 0.0);
        }
        assert!(motion.pose().1.idle_seconds > 0.0);
        motion.reset();
        assert_eq!(motion.pose().1.idle_seconds, 0.0);
    }

    #[test]
    fn locomotion_keeps_walking_through_an_autostep() {
        let mut motion = example_motion(settings(Some("Jump_Start"), Some("Jump_Loop")));
        let dt = 1.0 / 64.0;
        let stepping = MotorState3d {
            auto_stepping: true,
            locomotion_delta: Vec2::X * dt,
            ..motor(false, 3.0)
        };
        motion.step(stepping, Vec3::X, 2.0, dt);
        let first = motion.pose().1;
        assert!(first.walk_weight > 0.0 && first.walk_seconds > 0.0);
        assert_eq!(first.jump.unwrap().weight, 0.0);
        motion.step(
            MotorState3d {
                velocity: -Vec3::Y,
                ..stepping
            },
            Vec3::X,
            2.0,
            dt,
        );
        let next = motion.pose().1;
        assert!(next.walk_seconds > first.walk_seconds);
        assert_eq!(next.fall.unwrap().weight, 0.0);
    }

    #[test]
    fn locomotion_ledge_fall_skips_jump_and_retains_fall_through_velocity_jitter() {
        let mut motion = example_motion(settings(Some("Jump_Start"), Some("Jump_Loop")));
        let dt = 1.0 / 64.0;
        motion.step(motor(true, -4.0), Vec3::ZERO, 2.0, dt);
        assert_eq!(motion.pose().1.fall.unwrap().weight, 0.0);
        motion.step(motor(false, -1.0), Vec3::ZERO, 2.0, dt);
        let first = motion.pose().1;
        assert_eq!(first.jump.unwrap().weight, 0.0);
        let fall = first.fall.unwrap();
        assert!(fall.weight > 0.0 && fall.weight < 1.0);
        assert_eq!(fall.seconds, dt);

        motion.step(motor(false, 0.01), Vec3::ZERO, 2.0, dt);
        let later = motion.pose().1;
        assert_eq!(later.jump.unwrap().weight, 0.0);
        assert!(later.fall.unwrap().weight > fall.weight);
        assert_eq!(later.fall.unwrap().seconds, 2.0 * dt);
    }

    #[test]
    fn locomotion_clamps_jump_loops_fall_and_resets_airborne_blend() {
        let mut motion = example_motion(settings(Some("Jump_Start"), Some("Jump_Loop")));
        let dt = 1.0 / 64.0;
        let rising = motor(false, 3.0);
        for _ in 0..8 {
            motion.step(rising, Vec3::ZERO, 2.0, dt);
        }
        let jump = motion.pose().1.jump.unwrap();
        assert_eq!(jump.seconds, 0.03125);
        assert_eq!(jump.weight, 1.0);

        motion.step(motor(false, 0.0), Vec3::ZERO, 2.0, dt);
        let (_, pose) = motion.pose();
        let jump = pose.jump.unwrap();
        let fall = pose.fall.unwrap();
        assert_eq!(jump.seconds, 0.03125);
        assert!(jump.weight > 0.0 && jump.weight < 1.0);
        assert!(fall.weight > 0.0 && fall.weight < 1.0);
        assert_eq!(jump.weight + fall.weight, 1.0);
        assert_eq!(fall.seconds, dt);
        for _ in 0..7 {
            motion.step(motor(false, -2.0), Vec3::ZERO, 2.0, dt);
        }
        let fall = motion.pose().1.fall.unwrap();
        assert_eq!(fall.seconds, 0.0);
        assert_eq!(fall.weight, 1.0);
        assert_eq!(motion.pose().1.jump.unwrap().seconds, 0.0);

        let grounded_stride = MotorState3d {
            locomotion_delta: Vec2::X * dt,
            ..motor(true, 0.5)
        };
        motion.step(grounded_stride, Vec3::X, 2.0, dt);
        let land = motion.snapshot();
        assert!(land.walk_weight > 0.0);
        assert_eq!(land.jump.unwrap().weight, 0.0);
        let fading_fall = land.fall.unwrap();
        assert_eq!(fading_fall.clip, "Jump_Loop");
        assert_eq!(fading_fall.seconds, dt);
        assert!(fading_fall.weight > 0.0 && fading_fall.weight < 1.0);

        motion.reset();
        let reset = serde_json::to_value(motion.snapshot()).unwrap();
        assert_eq!(reset["idle_seconds"], 0.0);
        assert_eq!(reset["walk_seconds"], 0.0);
        assert_eq!(reset["walk_weight"], 0.0);
        assert_eq!(
            reset["jump"],
            serde_json::json!({"clip": "Jump_Start", "seconds": 0.0, "weight": 0.0})
        );
        assert_eq!(
            reset["fall"],
            serde_json::json!({"clip": "Jump_Loop", "seconds": 0.0, "weight": 0.0})
        );
        motion.step(rising, Vec3::ZERO, 2.0, dt);
        assert_eq!(motion.pose().1.jump.unwrap().seconds, dt);
        assert_eq!(motion.pose().1.fall.unwrap().weight, 0.0);
    }

    #[test]
    fn locomotion_falls_back_to_ground_for_unbound_airborne_phases() {
        let dt = 1.0 / 64.0;
        let mut fall_only = example_motion(settings(None, Some("Fall")));
        fall_only.step(motor(false, 3.0), Vec3::X, 2.0, dt);
        assert!(fall_only.pose().1.jump.is_none());
        assert_eq!(fall_only.pose().1.fall.unwrap().weight, 0.0);
        fall_only.step(motor(false, -1.0), Vec3::X, 2.0, dt);
        assert!(fall_only.pose().1.fall.unwrap().weight > 0.0);

        let mut jump_only = example_motion(settings(Some("Jump"), None));
        jump_only.step(motor(false, 3.0), Vec3::X, 2.0, dt);
        assert!(jump_only.pose().1.jump.unwrap().weight > 0.0);
        for _ in 0..8 {
            jump_only.step(motor(false, -1.0), Vec3::X, 2.0, dt);
        }
        let pose = jump_only.pose().1;
        assert_eq!(pose.jump.unwrap().weight, 0.0);
        assert!(pose.fall.is_none());
        assert_eq!(pose.walk_weight, 0.0);
        assert_eq!(pose.idle_seconds, 9.0 * dt);
    }
}
