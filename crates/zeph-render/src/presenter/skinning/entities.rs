use std::sync::Arc;

use anyhow::{Context, Result};
use glam::Mat4;
use zeph_asset::SkinAsset;
use zeph_scene::Visual;

use crate::{AnimationMarker, AnimationPlayback, ViewStyle, skinned::SkinSample};

use super::{EntityEventTracks, MeshSurfaces, SkinDrawInput, SkinnedDraw};

#[derive(Default)]
pub(crate) struct EntitySkins {
    assets: Vec<PreparedSkin>,
    bindings: Vec<(usize, AnimationPlayback)>,
    authored: bool,
    pub(crate) events: EntityEventTracks,
}

struct PreparedSkin {
    asset: Arc<SkinAsset>,
    draw: SkinnedDraw,
}

impl EntitySkins {
    pub(crate) fn new(authored: bool) -> Self {
        Self {
            authored,
            ..Self::default()
        }
    }

    pub(crate) fn prepare(
        &mut self,
        asset: Arc<SkinAsset>,
        (style, hdr): (ViewStyle, bool),
        surfaces: &mut MeshSurfaces,
    ) -> usize {
        let index = self.assets.len();
        let draw = SkinnedDraw::new(Some(&asset), style, hdr, surfaces);
        self.assets.push(PreparedSkin { asset, draw });
        index
    }

    pub(crate) fn bind(
        &mut self,
        asset: usize,
        playback: AnimationPlayback,
        markers: &[AnimationMarker],
        entity: &str,
    ) -> Visual {
        let slot = self.bindings.len() as u32;
        self.bindings.push((asset, playback));
        if !self.authored && !markers.is_empty() {
            self.events
                .add(slot, entity, &self.assets[asset].asset, playback, markers);
        }
        Visual::SkinnedEntity(slot)
    }

    pub(in crate::presenter) fn sample(
        &mut self,
        slot: u32,
        model: Mat4,
        sampled_seconds: f64,
        cursor_seconds: f64,
    ) -> Result<SkinDrawInput<'_>> {
        let &(asset, playback) = self
            .bindings
            .get(slot as usize)
            .context("missing entity animation binding")?;
        let PreparedSkin { asset, draw } = &mut self.assets[asset];
        // The authoring cursor can seek directly when its renderer is rebuilt.
        let seconds = if self.authored {
            cursor_seconds
        } else {
            sampled_seconds
        };
        Ok(SkinDrawInput {
            asset,
            draw,
            sample: SkinSample::Playback(playback, seconds),
            model,
        })
    }

    pub(in crate::presenter) fn motion_asset(&self, visual: Visual) -> Option<&Arc<SkinAsset>> {
        let Visual::SkinnedEntity(slot) = visual else {
            return None;
        };
        let &(asset, _) = self.bindings.get(slot as usize)?;
        Some(&self.assets[asset].asset)
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::{Extent, TextureSlots};

    use crate::{EntityVisual, MotionHistory, Project, SceneRenderer, SceneTextureCache};

    const SIZE: Extent = Extent {
        width: 640,
        height: 400,
    };

    #[test]
    fn entity_skins_share_preparation_and_preserve_independent_motion_in_ldr_and_hdr()
    -> anyhow::Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut project = Project::load(&path)?;
        let index = project.scene_index(Some("skin-playback-workshop"))?;
        let crate::Geometry::Entities(entities) = &mut project.scenes[index].geometry else {
            unreachable!()
        };
        for entity in &mut entities.entities {
            if let Some(EntityVisual::Skinned { markers, .. }) = &mut entity.visual {
                markers.clear();
            }
        }
        let time = Duration::from_millis(650);
        let mut cache = SceneTextureCache::default();
        let mut textures = TextureSlots::default();
        for hdr in [true, false] {
            if !hdr {
                project.scenes[index].hdr = None;
            }
            let mut active = SceneRenderer::new(&project, index)?;
            assert_eq!(active.entity_skins.assets.len(), 2);
            assert_eq!(active.entity_skins.bindings.len(), 3);
            active.prepare_textures(&project, &mut cache, |_| Ok(textures.insert(())))?;
            let mut history = MotionHistory::default();
            let (_, previous) = active.frame_at_current_pose_with_motion(
                &project,
                SIZE,
                Duration::ZERO,
                None,
                &mut history,
            )?;
            assert!(!previous.unwrap().continuous);
            history.commit();
            for tick in 1..=39 {
                active.advance_simulation(Duration::from_nanos(tick * 1_000_000_000 / 60))?;
            }
            let (frame, motion) = active.frame_at_current_pose_with_motion(
                &project,
                SIZE,
                time,
                None,
                &mut history,
            )?;
            let motion = motion.unwrap();
            assert!(motion.continuous);
            let vertices = if hdr {
                motion.hdr.unwrap().materials
            } else {
                motion.vertices
            };
            assert!(
                vertices.iter().any(|vertex| vertex.history_valid == 1
                    && vertex.previous_clip != vertex.current_clip)
            );
            let rendered: Vec<_> = frame.projected_positions().collect();
            frame.with_textures(&cache, None, |frame| frame.validate())?;
            let mut rebuilt = SceneRenderer::authored(&project, index)?;
            let frame = rebuilt.frame_at_current_pose(&project, SIZE, time)?;
            assert_eq!(frame.projected_positions().collect::<Vec<_>>(), rendered);

            for id in ["slow-arm", "blend-arm"] {
                let mut stopped = project.scenes[index].entities().unwrap().clone();
                let entity = stopped
                    .entities
                    .iter_mut()
                    .find(|entity| entity.id == id)
                    .unwrap();
                let Some(EntityVisual::Skinned { playback, .. }) = &mut entity.visual else {
                    unreachable!()
                };
                playback.speed = 0.0;
                let mut variant = SceneRenderer::preview_entities(&project, index, &stopped)?;
                let frame = variant.frame_at_current_pose(&project, SIZE, time)?;
                assert_ne!(
                    frame.projected_positions().collect::<Vec<_>>(),
                    rendered,
                    "{id}, HDR {hdr}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn authored_entity_markers_fire_at_independent_fixed_ticks_in_both_paths() -> anyhow::Result<()>
    {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut project = Project::load(&path)?;
        let index = project.scene_index(Some("skin-playback-workshop"))?;
        let time = |tick: u64| Duration::from_nanos((tick * 1_000_000_000).div_ceil(60));
        for hdr in [true, false] {
            if !hdr {
                project.scenes[index].hdr = None;
            }
            let mut scene = SceneRenderer::new(&project, index)?;
            let zero = scene.entity_animation_events().unwrap();
            assert_eq!(zero.tick, 0);
            assert_eq!(
                zero.tracks
                    .iter()
                    .map(|track| track.entity)
                    .collect::<Vec<_>>(),
                ["blend-arm", "robot", "slow-arm"]
            );
            assert_eq!(
                zero.tracks
                    .iter()
                    .map(|track| track.events.emitted)
                    .sum::<u64>(),
                0
            );
            assert!(
                SceneRenderer::authored(&project, index)?
                    .entity_animation_events()
                    .is_none()
            );
            for tick in 1..=80 {
                scene.advance_simulation(time(tick))?;
                if matches!(tick, 17 | 18 | 24 | 80) {
                    let state = scene.entity_animation_events().unwrap();
                    assert_eq!(state.tick, tick);
                    assert_eq!(state.tracks[0].events.emitted, u64::from(tick >= 18));
                    assert_eq!(state.tracks[1].events.emitted, 0);
                    assert_eq!(state.tracks[2].events.emitted, u64::from(tick >= 24));
                    if tick >= 18 {
                        assert_eq!(state.tracks[0].events.recent[0].marker.name, "blend_signal");
                        assert_eq!(state.tracks[0].events.recent[0].tick, 18);
                    }
                    if tick >= 24 {
                        assert_eq!(state.tracks[2].events.recent[0].marker.name, "slow_signal");
                        assert_eq!(state.tracks[2].events.recent[0].tick, 24);
                    }
                    let active = state
                        .tracks
                        .iter()
                        .filter_map(|track| track.events.bursts)
                        .map(|burst| burst.active)
                        .sum::<usize>();
                    assert_eq!(
                        active,
                        match tick {
                            18 => 18,
                            24 => 42,
                            _ => 0,
                        }
                    );
                    let frame = scene.frame_at_current_pose(&project, SIZE, time(tick))?;
                    assert_eq!(frame.particle_count() > 0, active > 0);
                }
            }
        }
        Ok(())
    }
}
