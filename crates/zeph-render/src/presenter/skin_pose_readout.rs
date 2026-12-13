use anyhow::Result;
use serde::Serialize;
use zeph_asset::{SkinAsset, SkinPose};

use super::SceneRenderer;
use crate::AnimationPlayback;

pub struct DirectClipSnapshot<'a> {
    pub index: usize,
    pub name: Option<&'a str>,
    pub seconds: f32,
    pub progress: f32,
}

impl<'a> DirectClipSnapshot<'a> {
    pub(in crate::presenter) fn from_playback(
        asset: &'a SkinAsset,
        playback: AnimationPlayback,
        clip: u16,
        sampled_seconds: f64,
    ) -> Option<Self> {
        let index = usize::from(clip);
        let duration = asset.clips().get(index)?.duration;
        let seconds = playback.clip_seconds(sampled_seconds, duration);
        Some(Self {
            index,
            name: asset.clip_name(index),
            seconds,
            progress: seconds / duration,
        })
    }
}

#[derive(Serialize)]
pub struct SkinPoseSnapshot<'a> {
    pub entity: &'a str,
    pub model: [f32; 16],
    pub palette: Vec<[f32; 16]>,
}

impl SceneRenderer {
    pub fn inspect_placed_direct_clips<R>(
        &self,
        entity: &str,
        inspect: impl FnOnce(DirectClipSnapshot<'_>, Option<(DirectClipSnapshot<'_>, f32)>) -> R,
    ) -> Option<R> {
        let runtime = self.runtime.as_ref()?;
        let sampled_seconds = runtime.with_render_world(|world| world.sample_seconds());
        let (asset, playback, seconds) = self.entity_skins.placed_direct_playback(
            entity,
            sampled_seconds,
            self.character.as_deref(),
        )?;
        let current = DirectClipSnapshot::from_playback(asset, playback, playback.clip, seconds)?;
        let blend = playback.blend_to.and_then(|clip| {
            DirectClipSnapshot::from_playback(asset, playback, clip, seconds)
                .map(|clip| (clip, playback.blend_weight))
        });
        Some(inspect(current, blend))
    }

    pub fn fixed_skin_pose<'a>(&self, entity: &'a str) -> Result<Option<SkinPoseSnapshot<'a>>> {
        let Some((id, _)) = self
            .authored_geometry
            .as_ref()
            .and_then(|geometry| geometry.entities().find(|(_, name)| *name == entity))
        else {
            return Ok(None);
        };
        let Some(runtime) = &self.runtime else {
            return Ok(None);
        };
        let (Some(model), Some((slot, asset))) = (
            runtime.fixed_visual_transform(id),
            self.entity_skins.placed_skin(entity),
        ) else {
            return Ok(None);
        };
        let seconds = self.elapsed.as_secs_f64();
        let tick_seconds = runtime.with_render_world(|world| world.sample_seconds());
        let mut pose = SkinPose::with_capacity(asset.joints().len());
        self.entity_skins.sample_joints(
            slot,
            None,
            (tick_seconds, seconds),
            self.character.as_deref(),
            &mut pose,
            false,
        )?;
        Ok(Some(SkinPoseSnapshot {
            entity,
            model: model.to_cols_array(),
            palette: pose
                .palette()
                .iter()
                .map(glam::Mat4::to_cols_array)
                .collect(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use super::*;
    use crate::Project;

    #[test]
    fn fixed_skin_readout_tracks_the_requested_pose_without_advancing_it() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let scene = project.scene_index(Some("skin-playback-workshop"))?;
        let mut renderer = SceneRenderer::new(&project, scene)?;
        let first = renderer.fixed_skin_pose("slow-arm")?.unwrap();
        renderer.sample_current_pose(Duration::from_millis(650))?;
        let later = renderer.fixed_skin_pose("slow-arm")?.unwrap();
        let repeated = renderer.fixed_skin_pose("slow-arm")?.unwrap();
        assert_eq!(later.entity, "slow-arm");
        assert_eq!(later.model, first.model);
        assert_ne!(later.palette, first.palette);
        assert_eq!(later.palette, repeated.palette);
        assert!(renderer.fixed_skin_pose("missing-entity")?.is_none());
        Ok(())
    }
}
