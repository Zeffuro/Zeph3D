use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{
    AssetId, CookedAssetDir, MeshMaterials, MeshVertex, SkinAsset, SkinPose, SkinTangentFrame,
};
use zeph_rhi::MAX_VERTICES;

use crate::{Geometry, Project, Scene};

mod clip_sample;
mod events;
pub(super) use clip_sample::SkinClipSample;
pub(super) use events::EventTrack;
pub use events::{AnimationEvent, AnimationEventSnapshot, AnimationMarker, MAX_ANIMATION_MARKERS};
pub use events::{EntityAnimationEventSnapshot, EntityAnimationTrackSnapshot};
pub(crate) use events::{validate_marker_fields, validate_markers};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SkinnedScene {
    pub asset: AssetId,
    #[serde(default)]
    clip: u16,
    #[serde(default)]
    blend_to: Option<u16>,
    #[serde(default)]
    blend_weight: f32,
    #[serde(default = "full_speed")]
    speed: f32,
    #[serde(default = "looping")]
    looping: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) markers: Vec<AnimationMarker>,
    #[serde(skip)]
    pub loaded: Option<Arc<SkinAsset>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnimationPlayback {
    pub clip: u16,
    pub blend_to: Option<u16>,
    pub blend_weight: f32,
    pub speed: f32,
    pub looping: bool,
}

impl Default for AnimationPlayback {
    fn default() -> Self {
        Self {
            clip: 0,
            blend_to: None,
            blend_weight: 0.0,
            speed: full_speed(),
            looping: looping(),
        }
    }
}

impl AnimationPlayback {
    pub(crate) fn sample_pose(
        self,
        asset: &SkinAsset,
        world_seconds: f64,
        pose: &mut SkinPose,
    ) -> Result<()> {
        let clip_time =
            |index: usize| self.clip_seconds(world_seconds, asset.clips()[index].duration);
        let first = usize::from(self.clip);
        if let Some(second) = self.blend_to.map(usize::from) {
            asset.sample_blended_pose(
                (first, clip_time(first)),
                (second, clip_time(second)),
                self.blend_weight,
                false,
                pose,
            )
        } else {
            asset.sample_pose(first, clip_time(first), false, pose)
        }
    }

    pub(crate) fn clip_seconds(self, world_seconds: f64, duration: f32) -> f32 {
        let time = world_seconds * f64::from(self.speed);
        let duration = f64::from(duration);
        if self.looping {
            time.rem_euclid(duration) as f32
        } else {
            time.min(duration) as f32
        }
    }

    pub(crate) fn validate(self) -> Result<()> {
        ensure!(
            (0.0..=8.0).contains(&self.speed),
            "animation speed must be in 0..=8"
        );
        ensure!(
            (0.0..=1.0).contains(&self.blend_weight),
            "animation blend weight must be in 0..=1"
        );
        ensure!(
            self.blend_to.is_some() || self.blend_weight == 0.0,
            "animation blend requires a second clip"
        );
        Ok(())
    }

    pub(crate) fn validate_clips(self, id: &AssetId, skin: &SkinAsset) -> Result<()> {
        self.validate()?;
        let valid_clip = |index: u16| usize::from(index) < skin.clips().len();
        ensure!(
            valid_clip(self.clip) && self.blend_to.is_none_or(valid_clip),
            "animation {id} references a missing clip"
        );
        Ok(())
    }
}

impl SkinnedScene {
    pub fn new(asset: AssetId, playback: AnimationPlayback) -> Self {
        Self {
            asset,
            clip: playback.clip,
            blend_to: playback.blend_to,
            blend_weight: playback.blend_weight,
            speed: playback.speed,
            looping: playback.looping,
            markers: Vec::new(),
            loaded: None,
        }
    }

    pub fn playback(&self) -> AnimationPlayback {
        AnimationPlayback {
            clip: self.clip,
            blend_to: self.blend_to,
            blend_weight: self.blend_weight,
            speed: self.speed,
            looping: self.looping,
        }
    }

    pub fn replace_playback(&mut self, playback: AnimationPlayback) -> AnimationPlayback {
        let before = self.playback();
        self.clip = playback.clip;
        self.blend_to = playback.blend_to;
        self.blend_weight = playback.blend_weight;
        self.speed = playback.speed;
        self.looping = playback.looping;
        before
    }

    pub fn validate(&self) -> Result<()> {
        self.playback().validate()
    }

    pub fn validate_asset(&self, skin: &SkinAsset) -> Result<()> {
        self.validate_playback(self.playback(), skin)?;
        events::validate_markers(skin, &self.markers)
    }

    pub(crate) fn replace_markers(
        &mut self,
        markers: Vec<AnimationMarker>,
    ) -> Result<Vec<AnimationMarker>> {
        let skin = self.loaded.as_deref().context("missing cooked animation")?;
        events::validate_markers(skin, &markers)?;
        Ok(std::mem::replace(&mut self.markers, markers))
    }

    pub fn validate_playback(&self, playback: AnimationPlayback, skin: &SkinAsset) -> Result<()> {
        playback.validate_clips(&self.asset, skin)?;
        ensure!(
            skin.indices().len() <= MAX_VERTICES,
            "animation {} exceeds the vertex submission limit of {MAX_VERTICES}",
            self.asset
        );
        Ok(())
    }
}

impl Project {
    pub(super) fn load_scene_skins(&mut self, assets: &CookedAssetDir) -> Result<()> {
        let mut loaded = HashMap::new();
        for scene in &mut self.scenes {
            let Geometry::Skinned(skin) = &mut scene.geometry else {
                continue;
            };
            let asset = match loaded.entry(skin.asset.clone()) {
                Entry::Occupied(slot) => slot.into_mut(),
                Entry::Vacant(slot) => slot.insert(Arc::new(
                    assets
                        .load_skin(&skin.asset)
                        .with_context(|| format!("scene {}", scene.id))?,
                )),
            };
            skin.validate_asset(asset)
                .with_context(|| format!("scene {}", scene.id))?;
            skin.loaded = Some(Arc::clone(asset));
        }
        for (id, asset) in loaded {
            let materials = skin_materials(&asset);
            self.validate_embedded_textures(&id, materials)?;
            self.register_embedded_textures(materials);
        }
        Ok(())
    }

    pub fn animation_asset(&self, id: &AssetId) -> Option<&SkinAsset> {
        self.shared_animation_asset(id).map(Arc::as_ref)
    }

    pub fn shared_animation_asset(&self, id: &AssetId) -> Option<&Arc<SkinAsset>> {
        self.entity_skins
            .get(id)
            .or_else(|| self.root_motion_sources.get(id))
            .or_else(|| {
                self.scenes.iter().find_map(|scene| match &scene.geometry {
                    Geometry::Skinned(skin) if &skin.asset == id => skin.loaded.as_ref(),
                    _ => None,
                })
            })
    }

    pub(crate) fn load_animation_asset(&self, id: &AssetId) -> Result<Arc<SkinAsset>> {
        if let Some(asset) = self.shared_animation_asset(id) {
            return Ok(Arc::clone(asset));
        }
        let root = self
            .cooked_asset_root
            .as_deref()
            .context("project has no cooked asset directory")?;
        Ok(Arc::new(CookedAssetDir::open(root)?.load_skin(id)?))
    }

    pub(super) fn load_entity_skins(&mut self, assets: &CookedAssetDir) -> Result<()> {
        let mut ids: Vec<_> = self.entity_skin_ids().cloned().collect();
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            let skin = match self.shared_animation_asset(&id) {
                Some(skin) => Arc::clone(skin),
                None => Arc::new(assets.load_skin(&id)?),
            };
            self.validate_embedded_textures(&id, skin_materials(&skin))?;
            self.register_entity_skin(id, skin);
        }
        self.validate_prefab_skins(&self.prefabs, &Default::default())?;
        Ok(())
    }

    pub(crate) fn register_entity_skin(&mut self, id: AssetId, skin: Arc<SkinAsset>) {
        self.register_embedded_textures(skin_materials(&skin));
        self.manifest_animation_ids.insert(id.clone());
        self.entity_skins.insert(id, skin);
    }

    pub(crate) fn validate_package_skin(&self, id: &AssetId) -> Result<()> {
        let loaded = self.animation_asset(id).with_context(|| {
            format!(
                "package animation asset {id} is missing or has not been validated in this project"
            )
        })?;
        let root = self
            .cooked_asset_root
            .as_deref()
            .context("project animations have no source directory")?;
        let current = CookedAssetDir::open(root)?
            .load_skin(id)
            .with_context(|| format!("validate package animation asset {id}"))?;
        ensure!(
            &current == loaded,
            "package animation asset {id} changed on disk. Reopen the project to load the new animation"
        );
        self.validate_embedded_textures(id, skin_materials(loaded))
    }
}

pub(super) fn skin_materials(skin: &SkinAsset) -> Option<&MeshMaterials> {
    skin.surfaces()?.materials.as_ref()
}

impl Scene {
    pub fn animation_markers(&self) -> Option<&[AnimationMarker]> {
        match &self.geometry {
            Geometry::Skinned(skin) => Some(&skin.markers),
            _ => None,
        }
    }

    pub fn animation_playback(&self) -> Option<AnimationPlayback> {
        match &self.geometry {
            Geometry::Skinned(skin) => Some(skin.playback()),
            _ => None,
        }
    }
}

fn full_speed() -> f32 {
    1.0
}
fn looping() -> bool {
    true
}

#[derive(Default)]
pub(super) struct SkinnedGeometry {
    pose: SkinPose,
    deformed: Vec<MeshVertex>,
    tangent_frames: Vec<SkinTangentFrame>,
}

#[derive(Clone, Copy)]
pub(super) enum SkinSample {
    Playback(AnimationPlayback, f64),
    Locomotion(
        crate::character::LocomotionPose,
        Option<crate::character::FootPlacementPose>,
    ),
    Machine(
        crate::animation_machine::AnimationMachinePose,
        Option<crate::character::FootPlacementPose>,
    ),
    InPlace {
        clip: u16,
        joint: u16,
        seconds: f32,
        fixed_root_rotation: bool,
    },
}

impl SkinSample {
    pub(super) fn sample_pose(self, asset: &SkinAsset, pose: &mut SkinPose) -> Result<()> {
        let correction = match self {
            Self::Playback(playback, seconds) => {
                return playback.sample_pose(asset, seconds, pose);
            }
            Self::Locomotion(sample, correction) => {
                sample_locomotion(asset, sample, pose)?;
                correction
            }
            Self::Machine(sample, correction) => {
                let current = (sample.current.clip, sample.current.seconds);
                if let Some(previous) = sample.previous {
                    asset.sample_blended_pose(
                        (previous.clip, previous.seconds),
                        current,
                        sample.weight,
                        false,
                        pose,
                    )?;
                } else {
                    asset.sample_pose(current.0, current.1, sample.current.looping, pose)?;
                }
                correction
            }
            Self::InPlace {
                clip,
                joint,
                seconds,
                fixed_root_rotation,
            } => {
                let clip = usize::from(clip);
                let joint = usize::from(joint);
                if fixed_root_rotation {
                    return asset
                        .sample_in_place_pose_with_fixed_root_rotation(clip, seconds, joint, pose);
                }
                return asset.sample_in_place_pose(clip, seconds, joint, pose);
            }
        };
        if let Some(correction) = correction {
            correction.apply(asset, pose)?;
        }
        Ok(())
    }
}

impl SkinnedGeometry {
    pub(super) fn sampled_vertices(&self) -> (&[MeshVertex], &[SkinTangentFrame]) {
        (&self.deformed, &self.tangent_frames)
    }

    pub fn sample(
        &mut self,
        asset: &SkinAsset,
        sample: SkinSample,
        with_tangents: bool,
    ) -> Result<(&[MeshVertex], &[SkinTangentFrame])> {
        sample.sample_pose(asset, &mut self.pose)?;
        if with_tangents {
            asset.skin_vertices_with_tangent_frames(
                &self.pose,
                &mut self.deformed,
                &mut self.tangent_frames,
            )?;
        } else {
            asset.skin_vertices(&self.pose, &mut self.deformed)?;
            self.tangent_frames.clear();
        }
        Ok((&self.deformed, &self.tangent_frames))
    }
}

fn sample_locomotion(
    asset: &SkinAsset,
    locomotion: crate::character::LocomotionPose,
    pose: &mut SkinPose,
) -> Result<()> {
    let idle = (locomotion.idle, locomotion.idle_seconds);
    let walk = (locomotion.walk, locomotion.walk_seconds);
    let Some(overlay) = locomotion_overlay(locomotion) else {
        return asset.sample_blended_pose(idle, walk, locomotion.walk_weight, true, pose);
    };
    asset.sample_layered_pose(
        ([idle, walk], locomotion.walk_weight),
        (overlay.clips, overlay.blend),
        overlay.weight,
        pose,
    )
}

struct LocomotionOverlay {
    clips: [(usize, f32, bool); 2],
    blend: f32,
    weight: f32,
}

fn locomotion_overlay(locomotion: crate::character::LocomotionPose) -> Option<LocomotionOverlay> {
    let jump = locomotion.jump.filter(|sample| sample.weight > 0.0);
    let fall = locomotion.fall.filter(|sample| sample.weight > 0.0);
    let (clips, blend, weight) = match (jump, fall) {
        (None, None) => return None,
        (Some(jump), None) => ([(jump.clip, jump.seconds, false); 2], 0.0, jump.weight),
        (None, Some(fall)) => ([(fall.clip, fall.seconds, true); 2], 0.0, fall.weight),
        (Some(jump), Some(fall)) => {
            let sum = jump.weight + fall.weight;
            (
                [
                    (jump.clip, jump.seconds, false),
                    (fall.clip, fall.seconds, true),
                ],
                fall.weight / sum,
                sum,
            )
        }
    };
    Some(LocomotionOverlay {
        clips,
        blend,
        weight: weight.min(1.0),
    })
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use glam::Vec3;
    use zeph_rhi::{AlphaMode, DrawTexture, Extent, TextureSlots};

    use crate::SceneRenderer;

    use super::*;

    #[test]
    fn project_texture_preload_supplies_white_for_entity_only_skinned_materials() -> Result<()> {
        let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = Project::read_with_assets(
            &showcase,
            br#"{
                "version":1,"title":"Entity skin","default_scene":"workshop",
                "scenes":[{
                    "id":"workshop","title":"Workshop","background":[0,0,0],
                    "geometry":{"type":"entities","entities":[
                        {"id":"arm","name":"Arm","visual":{"type":"skinned","asset":"anim/textured-signal-arm"}}
                    ]}
                }]
            }"#
            .as_slice(),
        )?;
        let mut textures = crate::SceneTextureCache::default();
        let mut handles = TextureSlots::default();
        let mut white_uploads = 0;
        textures.prepare_project(&project, |source| {
            if matches!(source, crate::TextureSource::White) {
                white_uploads += 1;
            }
            Ok(handles.insert(()))
        })?;
        assert_eq!(white_uploads, 1);
        SceneRenderer::new(&project, 0)?
            .frame(
                &project,
                Extent {
                    width: 640,
                    height: 400,
                },
                Duration::ZERO,
            )?
            .with_textures(&textures, None, |frame| frame.validate())?;
        Ok(())
    }

    #[test]
    fn textured_skin_keeps_uvs_tints_and_tangents_through_pose_sampling() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("textured-signal-arm"))?;
        let mut scene = SceneRenderer::new(&project, index)?;
        let mut textures = crate::SceneTextureCache::default();
        let mut handles = TextureSlots::default();
        scene.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
        assert_eq!(textures.resident_count(), 7);
        let mut sample = |seconds: f64| {
            scene
                .frame(
                    &project,
                    Extent {
                        width: 960,
                        height: 600,
                    },
                    Duration::from_secs_f64(seconds),
                )?
                .with_textures(&textures, None, |frame| {
                    frame.validate()?;
                    let opaque = frame
                        .draws
                        .iter()
                        .find(|draw| {
                            draw.alpha == AlphaMode::Opaque
                                && matches!(
                                    draw.texture,
                                    Some(DrawTexture::DetailedMaterial {
                                        separate_uvs: true,
                                        ..
                                    })
                                )
                        })
                        .context("missing textured skinned panel")?;
                    let mask = frame
                        .draws
                        .iter()
                        .find(|draw| draw.alpha == AlphaMode::Mask)
                        .context("missing skinned cutout")?;
                    assert_eq!(
                        frame
                            .draws
                            .iter()
                            .filter(|draw| draw.alpha == AlphaMode::Blend)
                            .map(|draw| draw.vertex_count)
                            .sum::<u32>(),
                        12
                    );
                    let vertex = frame.vertices[mask.first_vertex as usize];
                    assert!((vertex.color[3] - 0.75 * 0.95).abs() < 1e-6);
                    assert_eq!(vertex.color[..3], [0.65, 0.94, 1.0]);

                    let first = opaque.first_vertex as usize;
                    let last = first + opaque.vertex_count as usize;
                    let details = &frame.material_details[first..last];
                    for (&vertex, detail) in frame.vertices[first..last].iter().zip(details) {
                        let normal = Vec3::from_slice(&vertex.normal_roughness);
                        let tangent = Vec3::from_slice(&detail.tangent);
                        assert!(normal.dot(tangent).abs() < 1e-4);
                        assert!((tangent.length_squared() - 1.0).abs() < 1e-4);
                        assert_eq!(detail.tangent[3].abs(), 1.0);
                    }
                    assert_ne!(frame.vertices[first].uv, frame.material_uvs[first].normal);
                    Ok((frame.vertices[first].clip_position, details[0].tangent))
                })
        };
        let (position, tangent) = sample(0.0)?;
        let (moved, turned) = sample(0.8)?;
        assert_ne!(position, moved);
        assert_ne!(tangent, turned);

        let mut camera = crate::EditorCamera::for_scene(&project.scenes[index]);
        let mut blend_order = |camera: &crate::EditorCamera| {
            scene
                .frame_at_current_pose_with_camera(
                    &project,
                    Extent {
                        width: 960,
                        height: 600,
                    },
                    Duration::from_secs_f64(0.8),
                    camera,
                )?
                .with_textures(&textures, None, |frame| {
                    Ok(frame
                        .draws
                        .iter()
                        .filter(|draw| draw.alpha == AlphaMode::Blend)
                        .flat_map(|draw| {
                            let first = draw.first_vertex as usize;
                            let end = first + draw.vertex_count as usize;
                            frame.vertices[first..end]
                                .as_chunks::<6>()
                                .0
                                .iter()
                                .map(|primitive| primitive[0].color[0])
                        })
                        .collect::<Vec<_>>())
                })
        };
        let front = blend_order(&camera)?;
        camera.orbit(std::f32::consts::PI, -2.0 * camera.pitch())?;
        let rear = blend_order(&camera)?;
        assert_ne!(front, rear);
        assert!(front.iter().eq(rear.iter().rev()));
        Ok(())
    }

    #[test]
    fn showcase_animation_moves_the_skin_but_keeps_the_stand_fixed() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("signal-arm"))?)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let rest: Vec<_> = scene
            .frame_at_current_pose(&project, extent, Duration::ZERO)?
            .vertices
            .iter()
            .map(|vertex| vertex.clip_position)
            .collect();
        for tick in 1_u64..48 {
            let at = Duration::from_nanos((tick * 1_000_000_000).div_ceil(60));
            scene.frame(&project, extent, at)?;
        }
        let frame = scene.frame_at_current_pose(&project, extent, Duration::from_millis(800))?;
        assert_eq!(frame.vertices.len(), rest.len());
        assert!(
            frame.vertices[..72]
                .iter()
                .zip(&rest)
                .all(|(vertex, old)| vertex.clip_position == *old)
        );
        assert!(
            frame.vertices[72..]
                .iter()
                .zip(&rest[72..])
                .any(|(vertex, old)| (vertex.clip_position[0] - old[0]).abs() > 0.15)
        );
        assert!(frame.vertices.iter().all(|vertex| {
            let normal = Vec3::from_slice(&vertex.normal_roughness);
            normal.is_normalized() && vertex.color[3] == 1.0
        }));
        Ok(())
    }
}
