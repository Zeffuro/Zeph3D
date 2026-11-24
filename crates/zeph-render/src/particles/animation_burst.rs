use std::{collections::VecDeque, ops::Range, sync::Arc};

use anyhow::{Result, ensure};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::{SkinAsset, SkinPose};
use zeph_rhi::MAX_VERTICES;
use zeph_scene::FIXED_HZ;

use crate::{AnimationMarker, AnimationPlayback, geometry::QUAD_VERTICES, skinned::SkinnedScene};

use super::{Particle, ParticleEmitterSettings};

const MAX_ACTIVE: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnimationParticleBurst {
    pub joint: u16,
    pub count: u16,
    pub lifetime_ticks: u16,
    pub speed: f32,
    pub size: f32,
    pub color: [f32; 4],
}

impl Default for AnimationParticleBurst {
    fn default() -> Self {
        Self {
            joint: 0,
            count: 24,
            lifetime_ticks: 36,
            speed: 1.15,
            size: 0.18,
            color: [0.2, 0.8, 1.0, 0.95],
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct AnimationBurstSnapshot {
    pub spawned: u64,
    pub active: usize,
    pub dropped: u64,
}

fn capacity(asset: &SkinAsset) -> usize {
    ((MAX_VERTICES.saturating_sub(asset.indices().len())) / QUAD_VERTICES).min(MAX_ACTIVE)
}

pub(crate) fn validate_burst_fields(settings: AnimationParticleBurst) -> Result<()> {
    ensure!(
        (1..=64).contains(&settings.count),
        "particle burst count must be in 1..=64"
    );
    ensure!(
        (1..=600).contains(&settings.lifetime_ticks),
        "particle burst lifetime must be in 1..=600 ticks"
    );
    ensure!(
        (0.0..=16.0).contains(&settings.speed),
        "particle burst speed must be in 0..=16"
    );
    ensure!(
        (0.005..=2.0).contains(&settings.size),
        "particle burst size must be in 0.005..=2"
    );
    ensure!(
        settings
            .color
            .into_iter()
            .all(|channel| (0.0..=1.0).contains(&channel)),
        "particle burst color must be linear RGBA in 0..=1"
    );
    Ok(())
}

pub(crate) fn validate_burst_asset(
    asset: &SkinAsset,
    settings: AnimationParticleBurst,
) -> Result<()> {
    ensure!(
        usize::from(settings.joint) < asset.joints().len(),
        "particle burst references a missing joint"
    );
    ensure!(
        usize::from(settings.count) <= capacity(asset),
        "particle burst and skin exceed the scene's vertex budget"
    );
    Ok(())
}

pub(crate) fn entity_burst_capacity(
    playback: AnimationPlayback,
    markers: &[AnimationMarker],
) -> usize {
    if playback.speed == 0.0 {
        return 0;
    }
    let largest = markers
        .iter()
        .filter(|marker| marker.clip == playback.clip)
        .filter_map(|marker| marker.burst)
        .map(|burst| burst.count)
        .max()
        .unwrap_or(0);
    (2 * usize::from(largest)).min(MAX_ACTIVE)
}

#[derive(Clone)]
struct Birth {
    tick: u64,
    origin: Vec3,
    motion: ParticleEmitterSettings,
    ordinal: u128,
    particles: Range<u16>,
}

impl Birth {
    fn is_live(&self, tick: u64) -> bool {
        tick - self.tick < u64::from(self.motion.lifetime_ticks)
    }
}

pub(crate) struct BurstTrack {
    asset: Arc<SkinAsset>,
    playback: AnimationPlayback,
    pose: SkinPose,
    births: VecDeque<Birth>,
    prior_births: VecDeque<Birth>,
    latest_birth_tick: u64,
    capacity: usize,
    active_at_birth: usize,
    spawned: u64,
    dropped: u64,
}

impl BurstTrack {
    pub(crate) fn new(scene: &SkinnedScene) -> Option<Self> {
        let playback = scene.playback();
        if !scene
            .markers
            .iter()
            .any(|marker| marker.clip == playback.clip && marker.burst.is_some())
        {
            return None;
        }
        let asset = scene.loaded.as_ref()?;
        Some(Self::with_capacity(asset, playback, capacity(asset)))
    }

    pub(crate) fn for_playback(
        asset: &Arc<SkinAsset>,
        playback: AnimationPlayback,
        markers: &[AnimationMarker],
    ) -> Option<Self> {
        let capacity = entity_burst_capacity(playback, markers);
        (capacity != 0).then(|| Self {
            pose: SkinPose::with_capacity(asset.joints().len()),
            ..Self::with_capacity(asset, playback, capacity)
        })
    }

    fn with_capacity(asset: &Arc<SkinAsset>, playback: AnimationPlayback, capacity: usize) -> Self {
        Self {
            capacity,
            asset: Arc::clone(asset),
            playback,
            pose: SkinPose::default(),
            births: VecDeque::with_capacity(capacity),
            prior_births: VecDeque::with_capacity(capacity),
            latest_birth_tick: 0,
            active_at_birth: 0,
            spawned: 0,
            dropped: 0,
        }
    }

    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }

    pub(crate) fn prepare_tick(&mut self, tick: u64) -> Result<()> {
        self.playback
            .sample_pose(&self.asset, fixed_seconds(tick), &mut self.pose)?;
        // The live view can still be interpolating the pose before this burst.
        self.prior_births.clone_from(&self.births);
        self.latest_birth_tick = tick;
        self.births.retain(|birth| birth.is_live(tick));
        self.active_at_birth = self.births.iter().map(|birth| birth.particles.len()).sum();
        Ok(())
    }

    pub(crate) fn emit(
        &mut self,
        tick: u64,
        marker: &AnimationMarker,
        burst: AnimationParticleBurst,
        model: Mat4,
    ) {
        let count = usize::from(burst.count);
        let mut excess = (self.active_at_birth + count).saturating_sub(self.capacity);
        self.dropped += excess as u64;
        self.active_at_birth += count - excess;
        while excess != 0 {
            let oldest = self.births.front_mut().expect("live burst particles");
            let remove = oldest.particles.len().min(excess);
            oldest.particles.start += remove as u16;
            excess -= remove;
            if oldest.particles.is_empty() {
                self.births.pop_front();
            }
        }
        let [red, green, blue, _] = burst.color;
        self.births.push_back(Birth {
            tick,
            origin: model.transform_point3(
                self.pose
                    .joint_position(usize::from(burst.joint))
                    .expect("validated burst joint"),
            ),
            motion: ParticleEmitterSettings {
                seed: marker.time_ms ^ (u32::from(marker.clip) << 16),
                lifetime_ticks: burst.lifetime_ticks,
                velocity: [0.0, 0.24, 0.0],
                velocity_jitter: burst.speed,
                acceleration: [0.0, -0.5, 0.0],
                start_size: burst.size,
                end_size: burst.size * 0.28,
                start_color: burst.color,
                end_color: [red, green, blue, 0.0],
                ..ParticleEmitterSettings::default()
            },
            ordinal: u128::from(self.spawned),
            particles: 0..burst.count,
        });
        self.spawned += count as u64;
    }

    pub(crate) fn snapshot(&self, tick: u64) -> AnimationBurstSnapshot {
        AnimationBurstSnapshot {
            spawned: self.spawned,
            dropped: self.dropped,
            active: self
                .births
                .iter()
                .filter(|birth| birth.is_live(tick))
                .map(|birth| birth.particles.len())
                .sum(),
        }
    }

    pub(crate) fn samples(&self, seconds: f64) -> impl Iterator<Item = Particle> + '_ {
        let births = if seconds < fixed_seconds(self.latest_birth_tick) {
            &self.prior_births
        } else {
            &self.births
        };
        births
            .iter()
            .filter(move |birth| {
                seconds >= fixed_seconds(birth.tick)
                    && seconds
                        < fixed_seconds(
                            birth
                                .tick
                                .saturating_add(u64::from(birth.motion.lifetime_ticks)),
                        )
            })
            .flat_map(move |birth| {
                let age = ((seconds - fixed_seconds(birth.tick)) * f64::from(FIXED_HZ)) as f32;
                birth.particles.clone().map(move |index| {
                    let mut particle = birth
                        .motion
                        .sample_age(age, birth.ordinal + u128::from(index) + 1);
                    particle.position += birth.origin;
                    particle
                })
            })
    }
}

fn fixed_seconds(tick: u64) -> f64 {
    tick as f64 / f64::from(FIXED_HZ)
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::{Extent, TextureSlots};

    use crate::{
        Geometry, Project, SceneRenderer, SceneTextureCache,
        editing::{EditCommand, EditSession},
    };

    use super::*;

    const SCENE: &str = "signal-burst-workshop";
    const SIZE: Extent = Extent {
        width: 960,
        height: 600,
    };

    fn showcase() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
    }

    fn time(tick: u64) -> Duration {
        Duration::from_nanos((tick * 1_000_000_000).div_ceil(u64::from(FIXED_HZ)))
    }

    #[test]
    fn animation_burst_uses_birth_pose_and_trims_oldest_live_particles() -> Result<()> {
        let project = Project::load(&showcase())?;
        let index = project.scene_index(Some(SCENE))?;
        let Geometry::Skinned(scene) = &project.scenes[index].geometry else {
            unreachable!()
        };
        let marker = &scene.markers[0];
        let settings = AnimationParticleBurst {
            count: 48,
            ..marker.burst.unwrap()
        };
        let mut track = BurstTrack::new(scene).unwrap();
        track.prepare_tick(24)?;
        for _ in 0..3 {
            track.emit(24, marker, settings, Mat4::IDENTITY);
        }
        let snapshot = track.snapshot(24);
        assert_eq!(
            (snapshot.spawned, snapshot.active, snapshot.dropped),
            (144, 128, 16)
        );
        assert_eq!(track.births[0].particles, 16..48);

        let mut pose = SkinPose::default();
        scene.playback().sample_pose(&track.asset, 0.4, &mut pose)?;
        let origin = pose.joint_position(usize::from(settings.joint)).unwrap();
        assert_ne!(origin, pose.joint_position(0).unwrap());
        assert_eq!(track.samples(23.5 / f64::from(FIXED_HZ)).count(), 0);
        assert!(
            track
                .samples(fixed_seconds(24))
                .all(|particle| particle.position == origin)
        );
        let aged = track.samples(fixed_seconds(25)).next().unwrap();
        assert_ne!(aged.position, origin);
        track.prepare_tick(61)?;
        assert_eq!(track.samples(fixed_seconds(25)).next().unwrap(), aged);
        assert_eq!(track.snapshot(62).active, 0);
        Ok(())
    }

    #[test]
    fn animation_burst_dispatches_once_and_submits_on_the_hdr_frame() -> Result<()> {
        let root = showcase();
        let mut editor = EditSession::load(&root)?;
        let index = editor.project().scene_index(Some(SCENE))?;
        let mut markers = editor.project().scenes[index]
            .animation_markers()
            .unwrap()
            .to_vec();
        let mut invalid = markers[0].burst.unwrap();
        invalid.joint = u16::MAX;
        markers[0].burst = Some(invalid);
        assert!(
            editor
                .execute(EditCommand::SetAnimationMarkers {
                    scene: SCENE.into(),
                    markers
                })
                .is_err()
        );
        assert_eq!(editor.revision(), 0);

        let project = editor.project();
        let mut renderer = SceneRenderer::new(project, index)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        renderer.prepare_textures(project, &mut textures, |_| Ok(slots.insert(())))?;
        for tick in 1..24 {
            renderer.advance_simulation(time(tick))?;
        }
        for _ in 0..2 {
            let frame = renderer.frame_at_current_pose(project, SIZE, time(24))?;
            assert_eq!(frame.particle_count(), 30);
            frame.with_textures(&textures, None, |frame| {
                frame.validate()?;
                assert!(frame.draws.iter().any(|draw| draw.is_particle()));
                Ok(())
            })?;
        }
        let report = renderer.animation_events().unwrap();
        assert_eq!(report.emitted, 1);
        let bursts = report.bursts.unwrap();
        assert_eq!((bursts.spawned, bursts.active), (30, 30));
        for tick in 25..=62 {
            renderer.advance_simulation(time(tick))?;
        }
        let frame = renderer.frame_at_current_pose(project, SIZE, time(62))?;
        assert_eq!(frame.particle_count(), 0);
        Ok(())
    }

    #[test]
    fn animation_burst_live_frame_waits_for_the_displayed_joint_pose() -> Result<()> {
        let project = Project::load(&showcase())?;
        let index = project.scene_index(Some(SCENE))?;
        let mut renderer = SceneRenderer::new(&project, index)?;
        for tick in 1..24 {
            renderer.advance_simulation(time(tick))?;
        }
        let frame = renderer.frame(&project, SIZE, time(24))?;
        assert_eq!(frame.particle_count(), 0);
        assert_eq!(
            renderer.animation_events().unwrap().bursts.unwrap().active,
            30
        );
        let frame = renderer.frame(&project, SIZE, time(25))?;
        assert_eq!(frame.particle_count(), 30);
        Ok(())
    }

    #[test]
    fn animation_burst_batches_same_tick_events_and_retains_idle_ldr_motion() -> Result<()> {
        let mut edit = EditSession::load(&showcase())?;
        let index = edit.project().scene_index(Some(SCENE))?;
        let marker = edit.project().scenes[index].animation_markers().unwrap()[0].clone();
        let settings = AnimationParticleBurst {
            count: 48,
            ..marker.burst.unwrap()
        };
        let markers = [395, 396, 397, 398].map(|time_ms| AnimationMarker {
            clip: marker.clip,
            time_ms,
            name: format!("event-{time_ms}"),
            burst: (time_ms != 396).then_some(settings),
        });
        edit.execute(EditCommand::SetAnimationMarkers {
            scene: SCENE.into(),
            markers: markers.to_vec(),
        })?;
        edit.execute(EditCommand::SetEntityHdr {
            scene: SCENE.into(),
            hdr: None,
        })?;
        let project = edit.project();
        let mut renderer = SceneRenderer::new(project, index)?;
        let mut history = crate::MotionHistory::default();
        for tick in 1..23 {
            renderer.advance_simulation(time(tick))?;
        }
        let (_, motion) = renderer.frame_at_current_pose_with_motion(
            project,
            SIZE,
            time(23),
            None,
            &mut history,
        )?;
        assert!(motion.is_some());
        let (frame, motion) = renderer.frame_at_current_pose_with_motion(
            project,
            SIZE,
            time(24),
            None,
            &mut history,
        )?;
        assert_eq!(frame.particle_count(), 128);
        assert!(motion.is_none());
        let report = renderer.animation_events().unwrap();
        let bursts = report.bursts.unwrap();
        assert_eq!(
            (
                report.emitted,
                bursts.spawned,
                bursts.active,
                bursts.dropped
            ),
            (4, 144, 128, 16)
        );
        assert!(report.recent.iter().all(|event| event.tick == 24));
        for tick in 25..62 {
            renderer.advance_simulation(time(tick))?;
        }
        let (frame, motion) = renderer.frame_at_current_pose_with_motion(
            project,
            SIZE,
            time(62),
            None,
            &mut history,
        )?;
        assert_eq!(frame.particle_count(), 0);
        assert!(motion.is_some());
        Ok(())
    }
}
