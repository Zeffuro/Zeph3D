use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, MeshVertex, SkinAsset, SkinPose};
use zeph_rhi::MAX_VERTICES;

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
}

impl SkinnedScene {
    pub fn validate(&self) -> Result<()> {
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

    pub fn validate_asset(&self, skin: &SkinAsset) -> Result<()> {
        ensure!(
            skin.indices().len() <= MAX_VERTICES,
            "animation {} exceeds the vertex submission limit",
            self.asset
        );
        let valid_clip = |index: u16| usize::from(index) < skin.clips().len();
        ensure!(
            valid_clip(self.clip) && self.blend_to.is_none_or(valid_clip),
            "animation {} references a missing clip",
            self.asset
        );
        Ok(())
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
}

impl SkinnedGeometry {
    pub fn sample(
        &mut self,
        scene: &SkinnedScene,
        asset: &SkinAsset,
        world_seconds: f64,
    ) -> Result<&[MeshVertex]> {
        let time = world_seconds * f64::from(scene.speed);
        let clip_time = |index: usize| {
            let duration = f64::from(asset.clips()[index].duration);
            if scene.looping {
                time.rem_euclid(duration) as f32
            } else {
                time.min(duration) as f32
            }
        };
        let first = usize::from(scene.clip);
        if let Some(second) = scene.blend_to.map(usize::from) {
            asset.sample_blended_pose(
                (first, clip_time(first)),
                (second, clip_time(second)),
                scene.blend_weight,
                false,
                &mut self.pose,
            )?;
        } else {
            asset.sample_pose(first, clip_time(first), false, &mut self.pose)?;
        }
        asset.skin_vertices(&self.pose, &mut self.deformed)?;
        Ok(&self.deformed)
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use glam::Vec3;
    use zeph_rhi::Extent;

    use crate::{Project, SceneRenderer};

    use super::*;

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
