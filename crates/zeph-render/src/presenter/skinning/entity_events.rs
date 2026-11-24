use std::{collections::HashMap, sync::Arc};

use anyhow::Result;
use glam::Mat4;
use zeph_asset::SkinAsset;
use zeph_scene::{DrawInstance, Visual};

use crate::{
    AnimationMarker, AnimationPlayback,
    particles::{BurstTrack, Particle},
    skinned::{EntityAnimationEventSnapshot, EntityAnimationTrackSnapshot, EventTrack},
};

#[derive(Default)]
pub(crate) struct EntityEventTracks {
    tick: u64,
    tracks: Vec<EntityTrack>,
    burst_slots: HashMap<u32, usize>,
}

struct EntityTrack {
    entity: String,
    events: EventTrack,
    bursts: Option<BurstTrack>,
    model: Option<Mat4>,
}

impl EntityEventTracks {
    pub(crate) fn add(
        &mut self,
        slot: u32,
        entity: &str,
        asset: &Arc<SkinAsset>,
        playback: AnimationPlayback,
        markers: &[AnimationMarker],
    ) {
        if markers.is_empty() {
            return;
        }
        let bursts = BurstTrack::for_playback(asset, playback, markers);
        if bursts.is_some() {
            self.burst_slots.insert(slot, self.tracks.len());
        }
        self.tracks.push(EntityTrack {
            entity: entity.into(),
            events: EventTrack::for_playback(asset, playback, markers),
            bursts,
            model: None,
        });
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub(crate) fn has_bursts(&self) -> bool {
        !self.burst_slots.is_empty()
    }

    pub(crate) fn advance(&mut self, tick: u64, instances: &[DrawInstance]) -> Result<()> {
        if self.is_empty() || tick == self.tick {
            return Ok(());
        }
        if !self.burst_slots.is_empty() {
            for track in &mut self.tracks {
                track.model = None;
            }
            for instance in instances {
                if let Visual::SkinnedEntity(slot) = instance.visual
                    && let Some(&index) = self.burst_slots.get(&slot)
                {
                    self.tracks[index].model = Some(instance.transform);
                }
            }
        }
        for track in &mut self.tracks {
            track
                .events
                .advance_in_world(tick, track.bursts.as_mut(), track.model)?;
        }
        self.tick = tick;
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> Option<EntityAnimationEventSnapshot<'_>> {
        if self.is_empty() {
            return None;
        }
        let mut tracks: Vec<_> = self
            .tracks
            .iter()
            .map(|track| {
                let mut events = track.events.snapshot();
                events.bursts = track
                    .bursts
                    .as_ref()
                    .map(|bursts| bursts.snapshot(events.tick));
                EntityAnimationTrackSnapshot {
                    entity: &track.entity,
                    events,
                }
            })
            .collect();
        tracks.sort_unstable_by_key(|track| track.entity);
        Some(EntityAnimationEventSnapshot {
            tick: self.tick,
            tracks,
        })
    }

    pub(crate) fn samples(&self, seconds: f64) -> impl Iterator<Item = Particle> + '_ {
        self.tracks
            .iter()
            .filter_map(|track| track.bursts.as_ref())
            .flat_map(move |bursts| bursts.samples(seconds))
    }

    pub(crate) fn burst_capacity(&self) -> usize {
        self.tracks
            .iter()
            .filter_map(|track| track.bursts.as_ref())
            .map(BurstTrack::capacity)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use glam::{Quat, Vec3};
    use zeph_asset::SkinPose;
    use zeph_scene::{FIXED_HZ, Runtime};

    use crate::{Geometry, Project};

    use super::*;

    #[test]
    fn entity_events_keep_independent_world_births_when_a_visual_disappears() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let scene = &project.scenes[project.scene_index(Some("signal-burst-workshop"))?];
        let Geometry::Skinned(skin) = &scene.geometry else {
            unreachable!()
        };
        let asset = skin.loaded.as_ref().unwrap();
        let mut burst = skin.markers[0].burst.unwrap();
        burst.count = 3;
        let playback = skin.playback();
        let markers =
            [(1, "birth"), (25, "hidden"), (45, "return")].map(|(time_ms, name)| AnimationMarker {
                clip: playback.clip,
                time_ms,
                name: name.into(),
                burst: Some(burst),
            });
        let mut tracks = EntityEventTracks::default();
        tracks.add(12, "west", asset, playback, &markers);
        tracks.add(2, "east", asset, playback, &markers);
        tracks.add(
            4,
            "paused",
            asset,
            AnimationPlayback {
                speed: 0.0,
                ..playback
            },
            &markers,
        );
        assert_eq!(tracks.burst_capacity(), 12);

        let mut world = Runtime::default();
        let mut instance = |slot, transform| -> Result<_> {
            let visual = Visual::SkinnedEntity(slot);
            let entity = world.spawn(None, Default::default(), None, Some(visual))?;
            Ok(DrawInstance {
                entity,
                visual,
                transform,
            })
        };
        let west = instance(
            12,
            Mat4::from_scale_rotation_translation(
                Vec3::new(1.0, 2.0, 3.0),
                Quat::from_rotation_z(1.0),
                Vec3::new(5.0, 7.0, 11.0),
            ),
        )?;
        let east = instance(2, Mat4::from_translation(Vec3::splat(-5.0)))?;
        let seconds = |tick| f64::from(tick) / f64::from(FIXED_HZ);
        let origin = |tick, model: Mat4| -> Result<_> {
            let mut pose = SkinPose::default();
            playback.sample_pose(asset, seconds(tick), &mut pose)?;
            Ok(model.transform_point3(pose.joint_position(usize::from(burst.joint)).unwrap()))
        };
        tracks.advance(1, &[east, west])?;
        let first = tracks.samples(seconds(1)).collect::<Vec<_>>();
        assert_eq!(first.len(), 6);
        assert_eq!(first[0].position, origin(1, west.transform)?);
        assert_eq!(first[3].position, origin(1, east.transform)?);
        tracks.advance(1, &[])?;
        assert_eq!(tracks.samples(seconds(1)).collect::<Vec<_>>(), first);

        tracks.advance(2, &[east])?;
        let snapshot = tracks.snapshot().unwrap();
        let report = serde_json::to_value(snapshot)?;
        let per_entity = report["tracks"].as_array().unwrap();
        assert_eq!(report["tick"], 2);
        assert_eq!(per_entity[0]["entity"], "east");
        assert_eq!(per_entity[0]["bursts"]["spawned"], 6);
        assert_eq!(per_entity[1]["entity"], "paused");
        assert_eq!(per_entity[1]["emitted"], 0);
        assert_eq!(per_entity[2]["entity"], "west");
        assert_eq!(per_entity[2]["emitted"], 2);
        assert_eq!(per_entity[2]["bursts"]["active"], 3);
        assert_eq!(per_entity[2]["bursts"]["spawned"], 3);
        assert_eq!(tracks.samples(seconds(1)).collect::<Vec<_>>(), first);

        let returned = DrawInstance {
            transform: Mat4::from_translation(Vec3::splat(100.0)),
            ..west
        };
        let before_return = tracks.samples(seconds(2)).collect::<Vec<_>>();
        tracks.advance(3, &[returned, east])?;
        assert_eq!(
            tracks.samples(seconds(2)).collect::<Vec<_>>(),
            before_return
        );
        let returned_sample = tracks.samples(seconds(3)).nth(3).unwrap();
        assert_eq!(returned_sample.position, origin(3, returned.transform)?);
        Ok(())
    }
}
