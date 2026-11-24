use std::{
    collections::{BTreeSet, HashMap},
    f64::consts::{PI, TAU},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use glam::{DVec2, Vec2};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, SkinAsset};
use zeph_scene::FIXED_HZ;

use crate::{Project, Scene, skinned::skin_materials};

const MAX_SPEED: f64 = 24.0;
const MAX_YAW_RATE: f64 = 4.0 * PI;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RootMotionSettings {
    pub asset: AssetId,
    pub clip: u16,
    pub joint: u16,
    pub speed: f32,
    pub scale: f32,
    pub looping: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extract_yaw: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

impl RootMotionSettings {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.asset.as_str().starts_with("anim/"),
            "root motion requires a cooked animation asset"
        );
        ensure!(
            (0.1..=8.0).contains(&self.speed),
            "root motion playback speed must be in 0.1..=8"
        );
        ensure!(
            (0.01..=16.0).contains(&self.scale),
            "root motion translation scale must be in 0.01..=16"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct RootMotionSnapshot {
    pub phase_seconds: f64,
    pub requested_xz: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_yaw_degrees: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading_degrees: Option<f32>,
}

#[derive(Clone, Copy)]
struct RootKey {
    time: f64,
    position: DVec2,
    yaw: f64,
}

#[derive(Clone, Copy)]
pub(super) struct MotionStep {
    phase_ticks: f64,
    key: RootKey,
    displacement: Vec2,
    yaw_delta: f64,
    total_yaw: f64,
}

impl MotionStep {
    pub(super) fn displacement(self) -> Vec2 {
        self.displacement
    }

    pub(super) fn total_yaw(self) -> f32 {
        self.total_yaw as f32
    }
}

pub(super) struct RootMotion {
    keys: Vec<RootKey>,
    duration_ticks: f64,
    cycle_delta: DVec2,
    cycle_yaw: f64,
    speed: f64,
    looping: bool,
    pub(super) extract_yaw: bool,
    accepted: MotionStep,
}

impl RootMotion {
    pub(super) fn load(project: &Project, settings: &RootMotionSettings) -> Result<Self> {
        let context = || format!("root motion from {}", settings.asset);
        let asset = project
            .load_animation_asset(&settings.asset)
            .with_context(context)?;
        Self::new(&asset, settings).with_context(context)
    }

    fn new(asset: &SkinAsset, settings: &RootMotionSettings) -> Result<Self> {
        settings.validate()?;
        let index = usize::from(settings.joint);
        let joint = asset
            .joints()
            .get(index)
            .context("root motion joint is missing")?;
        ensure!(
            joint.parent.is_none(),
            "root motion requires a parentless skeleton joint"
        );
        let clip = asset
            .clips()
            .get(usize::from(settings.clip))
            .context("root motion clip is missing")?;
        let scale = f64::from(settings.scale);
        let speed = f64::from(settings.speed);
        let hz = f64::from(FIXED_HZ);
        let mut keys: Vec<RootKey> = Vec::with_capacity(clip.tracks[index].len());
        for key in &clip.tracks[index] {
            let [x, _, z] = key.transform.translation;
            let mut yaw = 0.0;
            if settings.extract_yaw {
                let [x, y, z, w] = key.transform.rotation;
                ensure!(
                    x.abs() <= 1e-5 && z.abs() <= 1e-5,
                    "root yaw requires upright rotation keys"
                );
                yaw = 2.0 * f64::from(y).atan2(f64::from(w));
                if let Some(last) = keys.last() {
                    let delta = wrap_yaw(yaw - last.yaw);
                    ensure!(
                        delta.abs() < PI - 1e-5,
                        "root yaw needs an intermediate key between headings 180 degrees apart"
                    );
                    yaw = last.yaw + delta;
                }
            }
            keys.push(RootKey {
                time: f64::from(key.time) * hz,
                position: DVec2::new(f64::from(x), f64::from(z)) * scale,
                yaw,
            });
        }
        ensure!(
            keys.windows(2)
                .any(|pair| pair[0].position != pair[1].position
                    || (pair[0].yaw - pair[1].yaw).abs() > 1e-9),
            "root motion clip has no enabled planar translation or yaw on that joint"
        );
        for pair in keys.windows(2) {
            let [from, to] = [pair[0], pair[1]];
            let seconds = (to.time - from.time) / hz;
            ensure!(
                (to.position - from.position).length() * speed <= MAX_SPEED * seconds,
                "root motion exceeds {MAX_SPEED} world units per second at the selected scale and speed"
            );
            ensure!(
                (to.yaw - from.yaw).abs() * speed
                    <= MAX_YAW_RATE * seconds * (1.0 + f64::from(f32::EPSILON)),
                "root motion exceeds 720 degrees per second at the selected speed"
            );
        }
        let first = keys[0];
        let last = *keys.last().unwrap();
        Ok(Self {
            keys,
            duration_ticks: f64::from(clip.duration) * hz,
            cycle_delta: last.position - first.position,
            cycle_yaw: last.yaw - first.yaw,
            speed,
            looping: settings.looping,
            extract_yaw: settings.extract_yaw,
            accepted: MotionStep {
                phase_ticks: 0.0,
                key: first,
                displacement: Vec2::ZERO,
                yaw_delta: 0.0,
                total_yaw: 0.0,
            },
        })
    }

    pub(super) fn request(&self, input: Vec2, heading: Option<Vec2>) -> MotionStep {
        let magnitude = input.length();
        if magnitude == 0.0 {
            return MotionStep {
                displacement: Vec2::ZERO,
                yaw_delta: 0.0,
                ..self.accepted
            };
        }
        let time = self.accepted.phase_ticks + self.speed * f64::from(magnitude);
        let (phase, cycles) = if self.looping {
            (
                time.rem_euclid(self.duration_ticks),
                (time / self.duration_ticks).floor(),
            )
        } else {
            (time.min(self.duration_ticks), 0.0)
        };
        let key = self.sample(phase);
        // Add the displacement across each wrap so resetting the clip never pulls the actor back.
        let local =
            (key.position - self.accepted.key.position + self.cycle_delta * cycles).as_vec2();
        let yaw_delta = key.yaw - self.accepted.key.yaw + self.cycle_yaw * cycles;
        let mut forward = input / magnitude;
        if let Some(heading) = heading {
            let right = Vec2::new(-heading.y, heading.x);
            forward = right * forward.x - heading * forward.y;
        }
        let right = Vec2::new(-forward.y, forward.x);
        MotionStep {
            phase_ticks: phase,
            key,
            displacement: right * local.x - forward * local.y,
            yaw_delta,
            total_yaw: if self.extract_yaw {
                wrap_yaw(self.accepted.total_yaw + yaw_delta)
            } else {
                0.0
            },
        }
    }

    fn sample(&self, phase: f64) -> RootKey {
        let after = self.keys.partition_point(|key| key.time <= phase);
        if after == 0 {
            return self.keys[0];
        }
        let from = self.keys[after - 1];
        if let Some(&to) = self.keys.get(after) {
            let t = (phase - from.time) / (to.time - from.time);
            RootKey {
                time: phase,
                position: from.position.lerp(to.position, t),
                yaw: from.yaw + (to.yaw - from.yaw) * t,
            }
        } else {
            from
        }
    }

    pub(super) fn commit(&mut self, step: MotionStep) {
        self.accepted = step;
    }

    pub(super) fn reset(&mut self) {
        self.accepted = MotionStep {
            phase_ticks: 0.0,
            key: self.keys[0],
            displacement: Vec2::ZERO,
            yaw_delta: 0.0,
            total_yaw: 0.0,
        };
    }

    pub(super) fn snapshot(&self) -> RootMotionSnapshot {
        RootMotionSnapshot {
            phase_seconds: self.accepted.phase_ticks / f64::from(FIXED_HZ),
            requested_xz: self.accepted.displacement.to_array(),
            requested_yaw_degrees: self
                .extract_yaw
                .then(|| self.accepted.yaw_delta.to_degrees() as f32),
            heading_degrees: None,
        }
    }
}

fn wrap_yaw(angle: f64) -> f64 {
    (angle + PI).rem_euclid(TAU) - PI
}

impl Project {
    pub(crate) fn validate_root_motion(
        &self,
        settings: &RootMotionSettings,
    ) -> Result<Arc<SkinAsset>> {
        settings.validate()?;
        let asset = self.load_animation_asset(&settings.asset)?;
        RootMotion::new(&asset, settings)?;
        if settings.avatar.is_some() {
            self.validate_avatar_skin(&settings.asset, &asset)?;
        }
        Ok(asset)
    }

    fn validate_avatar_skin(&self, id: &AssetId, asset: &SkinAsset) -> Result<()> {
        ensure!(
            asset.indices().len() <= zeph_rhi::MAX_VERTICES,
            "avatar animation {id} exceeds the vertex submission limit"
        );
        self.validate_embedded_textures(id, skin_materials(asset))
    }

    pub(crate) fn load_root_motion_sources(&mut self) -> Result<()> {
        let mut sources = HashMap::<AssetId, Arc<SkinAsset>>::new();
        let mut avatars = BTreeSet::new();
        for scene in &self.scenes {
            if let Some(settings) = scene
                .character()
                .and_then(|character| character.root_motion.as_ref())
            {
                let context =
                    || format!("root motion from {} in scene {}", settings.asset, scene.id);
                if let Some(asset) = sources.get(&settings.asset) {
                    RootMotion::new(asset, settings).with_context(context)?;
                } else {
                    let asset = self.validate_root_motion(settings).with_context(context)?;
                    sources.insert(settings.asset.clone(), asset);
                }
                if settings.avatar.is_some() {
                    avatars.insert(settings.asset.clone());
                }
            }
        }
        for id in avatars {
            let asset = &sources[&id];
            self.validate_avatar_skin(&id, asset)?;
            self.register_embedded_textures(skin_materials(asset));
        }
        self.root_motion_sources = sources;
        Ok(())
    }
}

impl Scene {
    pub fn root_motion_asset(&self) -> Option<&AssetId> {
        self.character()?
            .root_motion
            .as_ref()
            .map(|settings| &settings.asset)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::editing::{EditCommand, EditSession};

    use super::*;

    const COURSE: &str = "root-motion-course";

    fn showcase() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
    }

    fn advance(motion: &mut RootMotion, input: Vec2, ticks: u32) -> Vec2 {
        (0..ticks)
            .map(|_| {
                let step = motion.request(input, None);
                motion.commit(step);
                step.displacement()
            })
            .sum()
    }

    #[test]
    fn root_motion_accumulates_clip_travel_across_wraps_and_rotates_with_input() -> Result<()> {
        let project = Project::load(&showcase())?;
        let scene = &project.scenes[project.scene_index(Some(COURSE))?];
        let mut settings = scene.character().unwrap().root_motion.clone().unwrap();
        let mut motion = RootMotion::load(&project, &settings)?;
        let first = advance(&mut motion, Vec2::NEG_Y, 15);
        assert!(first.abs_diff_eq(Vec2::new(0.0, -0.36), 1.0e-5));
        let phase = motion.snapshot().phase_seconds;
        assert_eq!(advance(&mut motion, Vec2::ZERO, 10), Vec2::ZERO);
        assert_eq!(motion.snapshot().phase_seconds, phase);
        let rest = advance(&mut motion, Vec2::NEG_Y, 105);
        assert!((first + rest).abs_diff_eq(Vec2::new(0.0, -4.32), 1.0e-5));

        motion.reset();
        let right = advance(&mut motion, Vec2::X * 0.5, 120);
        assert!(right.abs_diff_eq(Vec2::new(2.16, 0.0), 1.0e-5));
        assert_eq!(motion.snapshot().phase_seconds, 0.0);
        settings.speed = 0.5;
        let mut half_rate = RootMotion::load(&project, &settings)?;
        assert!(
            advance(&mut half_rate, Vec2::NEG_Y, 120).abs_diff_eq(Vec2::new(0.0, -2.16), 1.0e-5)
        );
        assert_eq!(half_rate.snapshot().phase_seconds, 0.0);
        settings.speed = 1.0;
        settings.looping = false;
        let mut single = RootMotion::load(&project, &settings)?;
        let distance = advance(&mut single, Vec2::NEG_Y, 61);
        assert!(distance.abs_diff_eq(Vec2::new(0.0, -2.16), 1.0e-5));
        assert_eq!(single.snapshot().phase_seconds, 1.0);
        assert_eq!(advance(&mut single, Vec2::NEG_Y, 60), Vec2::ZERO);
        Ok(())
    }

    #[test]
    fn root_motion_authoring_rejects_bad_sources_and_preserves_asset_closure() -> Result<()> {
        let path = showcase();
        let mut edit = EditSession::load(&path)?;
        let index = edit.project().scene_index(Some(COURSE))?;
        let character = edit.project().scenes[index].character().unwrap().clone();
        let original = character.root_motion.as_deref().unwrap();
        assert!(
            edit.project()
                .cooked_asset_ids()
                .any(|id| id == &original.asset)
        );
        assert!(
            edit.inspect_scene(COURSE)?
                .assets
                .contains(&&original.asset)
        );
        for invalid in [
            RootMotionSettings {
                clip: 10,
                ..original.clone()
            },
            RootMotionSettings {
                asset: AssetId::parse("anim/unknown-stride")?,
                ..original.clone()
            },
            RootMotionSettings {
                asset: AssetId::parse("anim/textured-signal-arm")?,
                joint: 2,
                ..original.clone()
            },
            RootMotionSettings {
                scale: 16.0,
                speed: 8.0,
                ..original.clone()
            },
        ] {
            let mut draft = character.clone();
            draft.root_motion = Some(Box::new(invalid));
            assert!(
                edit.execute(EditCommand::SetCharacter {
                    scene: COURSE.into(),
                    character: Some(Box::new(draft))
                })
                .is_err()
            );
            assert_eq!(edit.revision(), 0);
        }

        let mut draft = character.clone();
        draft.root_motion.as_mut().unwrap().scale = 0.5;
        edit.execute(EditCommand::SetCharacter {
            scene: COURSE.into(),
            character: Some(Box::new(draft.clone())),
        })?;
        edit.execute(EditCommand::Undo {})?;
        assert_eq!(edit.project().scenes[index].character(), Some(&character));
        edit.execute(EditCommand::Redo {})?;
        let reopened = Project::read_with_assets(&path, edit.manifest_json()?.as_slice())?;
        assert_eq!(reopened.scenes[index].character(), Some(&draft));
        Ok(())
    }

    #[test]
    fn root_motion_source_uses_the_open_project_snapshot_for_play() -> Result<()> {
        let mut project = Project::load(&showcase())?;
        let index = project.scene_index(Some(COURSE))?;
        let asset = project.scenes[index].root_motion_asset().unwrap().clone();
        assert!(
            project
                .scenes
                .iter()
                .all(|scene| scene.skin_id() != Some(&asset))
        );
        assert!(project.animation_asset(&asset).is_some());
        project.cooked_asset_root = None;
        let renderer = crate::SceneRenderer::new(&project, index)?;
        assert!(renderer.character_snapshot().unwrap().root_motion.is_some());
        Ok(())
    }
}

#[cfg(test)]
mod yaw_tests;
