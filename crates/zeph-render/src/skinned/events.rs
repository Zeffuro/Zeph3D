use std::collections::{HashSet, VecDeque};

use anyhow::{Context, Result, ensure};
use glam::Mat4;
use serde::{Deserialize, Serialize};
use zeph_asset::SkinAsset;
use zeph_scene::FIXED_HZ;

use crate::{
    AnimationBurstSnapshot, AnimationParticleBurst, AnimationPlayback,
    particles::{BurstTrack, validate_burst_asset, validate_burst_fields},
};

use super::SkinnedScene;

pub const MAX_ANIMATION_MARKERS: usize = 64;
const MAX_RECENT_EVENTS: usize = 64;
const MAX_MARKER_NAME_BYTES: usize = 48;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationMarker {
    pub clip: u16,
    pub time_ms: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burst: Option<AnimationParticleBurst>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct AnimationEvent<'a> {
    pub tick: u64,
    pub cycle: u64,
    #[serde(flatten)]
    pub marker: &'a AnimationMarker,
}

#[derive(Debug, Serialize)]
pub struct AnimationEventSnapshot<'a> {
    pub tick: u64,
    pub emitted: u64,
    pub recent: Vec<AnimationEvent<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bursts: Option<AnimationBurstSnapshot>,
}

#[derive(Debug, Serialize)]
pub struct EntityAnimationEventSnapshot<'a> {
    pub tick: u64,
    pub tracks: Vec<EntityAnimationTrackSnapshot<'a>>,
}

#[derive(Debug, Serialize)]
pub struct EntityAnimationTrackSnapshot<'a> {
    pub entity: &'a str,
    #[serde(flatten)]
    pub events: AnimationEventSnapshot<'a>,
}

pub(crate) fn validate_marker_fields(markers: &[AnimationMarker]) -> Result<()> {
    ensure!(
        markers.len() <= MAX_ANIMATION_MARKERS,
        "animation has more than {MAX_ANIMATION_MARKERS} markers"
    );
    let mut times = HashSet::with_capacity(markers.len());
    for marker in markers {
        ensure!(
            marker.time_ms > 0,
            "animation marker time must be within its clip and greater than zero"
        );
        ensure!(
            !marker.name.is_empty()
                && marker.name.len() <= MAX_MARKER_NAME_BYTES
                && marker
                    .name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "animation marker name must contain 1 to {MAX_MARKER_NAME_BYTES} ASCII letters, digits, hyphens or underscores"
        );
        ensure!(
            times.insert((marker.clip, marker.time_ms)),
            "animation markers must have unique times within a clip"
        );
        if let Some(burst) = marker.burst {
            validate_burst_fields(burst)
                .with_context(|| format!("animation marker {:?}", marker.name))?;
        }
    }
    Ok(())
}

pub(crate) fn validate_markers(skin: &SkinAsset, markers: &[AnimationMarker]) -> Result<()> {
    validate_marker_fields(markers)?;
    for marker in markers {
        let clip = skin
            .clips()
            .get(usize::from(marker.clip))
            .context("animation marker references a missing clip")?;
        ensure!(
            seconds(marker.time_ms) <= f64::from(clip.duration),
            "animation marker time must be within its clip and greater than zero"
        );
        if let Some(burst) = marker.burst {
            validate_burst_asset(skin, burst)
                .with_context(|| format!("animation marker {:?}", marker.name))?;
        }
    }
    Ok(())
}

fn seconds(milliseconds: u32) -> f64 {
    f64::from(milliseconds) / 1000.0
}

pub(crate) struct EventTrack {
    markers: Vec<AnimationMarker>,
    recent: VecDeque<(u64, u64, usize)>,
    tick: u64,
    emitted: u64,
    duration: f64,
    speed: f64,
    looping: bool,
}

impl EventTrack {
    pub(crate) fn new(scene: &SkinnedScene) -> Option<Self> {
        let asset = scene.loaded.as_deref()?;
        Some(Self::for_playback(asset, scene.playback(), &scene.markers))
    }

    pub(crate) fn for_playback(
        asset: &SkinAsset,
        playback: AnimationPlayback,
        markers: &[AnimationMarker],
    ) -> Self {
        let duration = asset.clips()[usize::from(playback.clip)].duration;
        let mut markers: Vec<_> = markers
            .iter()
            .filter(|marker| marker.clip == playback.clip)
            .cloned()
            .collect();
        markers.sort_unstable_by_key(|marker| marker.time_ms);
        Self {
            recent: if markers.is_empty() || playback.speed == 0.0 {
                VecDeque::new()
            } else {
                VecDeque::with_capacity(MAX_RECENT_EVENTS)
            },
            markers,
            tick: 0,
            emitted: 0,
            duration: f64::from(duration),
            speed: f64::from(playback.speed),
            looping: playback.looping,
        }
    }

    pub(crate) fn advance(&mut self, tick: u64, bursts: Option<&mut BurstTrack>) -> Result<()> {
        self.advance_in_world(tick, bursts, Some(Mat4::IDENTITY))
    }

    pub(crate) fn advance_in_world(
        &mut self,
        tick: u64,
        bursts: Option<&mut BurstTrack>,
        model: Option<Mat4>,
    ) -> Result<()> {
        debug_assert!(tick >= self.tick);
        if self.markers.is_empty() || self.speed == 0.0 {
            self.tick = tick;
            return Ok(());
        }
        let mut bursts = bursts.zip(model);
        for step in self.tick..tick {
            let bursts = bursts.as_mut().map(|(track, model)| (&mut **track, *model));
            self.step(step + 1, bursts)?;
            self.tick = step + 1;
        }
        Ok(())
    }

    fn step(&mut self, tick: u64, mut bursts: Option<(&mut BurstTrack, Mat4)>) -> Result<()> {
        let clip_time = |tick| (tick as f64 / f64::from(FIXED_HZ)) * self.speed;
        let previous = clip_time(tick - 1);
        let current = clip_time(tick);
        let cycle = |time| {
            if self.looping {
                (time / self.duration) as u64
            } else {
                0
            }
        };
        let hits = (cycle(previous)..=cycle(current)).flat_map(|cycle| {
            let start = cycle as f64 * self.duration;
            let first = self
                .markers
                .partition_point(|marker| start + seconds(marker.time_ms) <= previous);
            let end = self
                .markers
                .partition_point(|marker| start + seconds(marker.time_ms) <= current);
            (first..end).map(move |index| (cycle, index))
        });
        if let Some((bursts, _)) = &mut bursts
            && hits
                .clone()
                .any(|(_, index)| self.markers[index].burst.is_some())
        {
            bursts.prepare_tick(tick)?;
        }
        for (cycle, index) in hits {
            let marker = &self.markers[index];
            if let (Some((bursts, model)), Some(settings)) = (&mut bursts, marker.burst) {
                bursts.emit(tick, marker, settings, *model);
            }
            if self.recent.len() == MAX_RECENT_EVENTS {
                self.recent.pop_front();
            }
            self.recent.push_back((tick, cycle, index));
            self.emitted += 1;
        }
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> AnimationEventSnapshot<'_> {
        AnimationEventSnapshot {
            tick: self.tick,
            emitted: self.emitted,
            bursts: None,
            recent: self
                .recent
                .iter()
                .map(|&(tick, cycle, index)| AnimationEvent {
                    tick,
                    cycle,
                    marker: &self.markers[index],
                })
                .collect(),
        }
    }

    pub(crate) fn tick(&self) -> u64 {
        self.tick
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use crate::{
        Project, SceneRenderer,
        editing::{EditCommand, EditSession},
    };

    use super::*;

    fn marker(clip: u16, time_ms: u32, name: &str) -> AnimationMarker {
        AnimationMarker {
            clip,
            time_ms,
            name: name.into(),
            burst: None,
        }
    }

    #[test]
    fn animation_events_cross_endpoints_and_keep_recent_history_bounded() -> Result<()> {
        let mut track = EventTrack {
            markers: vec![marker(0, 15, "middle"), marker(0, 25, "end")],
            recent: VecDeque::new(),
            tick: 0,
            emitted: 0,
            duration: 0.025,
            speed: 8.0,
            looping: true,
        };
        track.advance(1, None)?;
        assert_eq!(track.emitted, 10);
        assert_eq!(track.recent.back(), Some(&(1, 4, 1)));
        track.advance(1, None)?;
        assert_eq!(track.emitted, 10);
        track.advance(10, None)?;
        assert_eq!(track.emitted, 106);
        assert_eq!(track.recent.len(), MAX_RECENT_EVENTS);
        assert_eq!(track.recent.back(), Some(&(10, 52, 1)));
        track.looping = false;
        track.tick = 0;
        track.emitted = 0;
        track.recent.clear();
        track.advance(20, None)?;
        assert_eq!(track.emitted, 2);
        assert_eq!(
            track.recent.into_iter().collect::<Vec<_>>(),
            [(1, 0, 0), (1, 0, 1)]
        );
        Ok(())
    }

    #[test]
    fn animation_event_authoring_and_runtime_share_the_primary_clip() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut edit = EditSession::load(&root)?;
        let scene = "gltf-signal-arm";
        let index = edit.project().scene_index(Some(scene))?;
        let original = edit.project().scenes[index]
            .animation_markers()
            .unwrap()
            .to_vec();
        let set_markers = |markers| EditCommand::SetAnimationMarkers {
            scene: scene.into(),
            markers,
        };
        let before = edit.revision();
        for invalid in [
            marker(0, 0, "at_zero"),
            marker(0, u32::MAX, "after_clip"),
            marker(0, 1, "invalid name"),
            marker(u16::MAX, 1, "missing_clip"),
            original[0].clone(),
        ] {
            let mut candidate = original.clone();
            candidate.push(invalid);
            assert!(edit.execute(set_markers(candidate)).is_err());
            assert_eq!(edit.revision(), before);
        }
        let markers = vec![marker(1, 2, "blend_only"), marker(0, 400, "primary")];
        edit.execute(set_markers(markers.clone()))?;
        edit.execute(EditCommand::Undo {})?;
        assert_eq!(
            edit.project().scenes[index].animation_markers(),
            Some(original.as_slice())
        );
        edit.execute(EditCommand::Redo {})?;
        let project = Project::read_with_assets(&root, edit.manifest_json()?.as_slice())?;
        assert_eq!(
            project.scenes[index].animation_markers(),
            Some(markers.as_slice())
        );

        let mut playing = SceneRenderer::new(&project, index)?;
        let tick_time =
            |tick: u64| Duration::from_nanos((tick * 1_000_000_000).div_ceil(u64::from(FIXED_HZ)));
        for tick in 1..24 {
            playing.advance_simulation(tick_time(tick))?;
        }
        assert_eq!(playing.animation_events().unwrap().emitted, 0);
        for _ in 0..2 {
            playing.frame_at_current_pose(&project, zeph_rhi::Extent::default(), tick_time(24))?;
        }
        let report = playing.animation_events().unwrap();
        assert_eq!((report.tick, report.emitted), (24, 1));
        assert_eq!(report.recent[0].marker, &markers[1]);
        assert_eq!(report.recent[0].tick, 24);
        assert_eq!(report.recent[0].cycle, 0);
        assert!(
            SceneRenderer::authored(&project, index)?
                .animation_events()
                .is_none()
        );
        Ok(())
    }
}
