use std::f32::consts::TAU;

use anyhow::{Result, ensure};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_rhi::Vertex;

use crate::materials::{self, View};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SceneAudio {
    asset: AssetId,
    center: [f32; 3],
    travel: f32,
    period_seconds: f32,
    gain: f32,
}

impl SceneAudio {
    pub const LISTENER_POSITION: [f32; 3] = [0.0; 3];

    pub fn asset(&self) -> &AssetId {
        &self.asset
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn position(&self, seconds: f32) -> [f32; 3] {
        let phase = seconds.rem_euclid(self.period_seconds) / self.period_seconds;
        let mut position = self.center;
        position[0] -= self.travel * (phase * TAU).cos();
        position
    }

    pub(super) fn validate(&self) -> Result<()> {
        self.asset.audio_relative_path()?;
        ensure!(
            self.center
                .iter()
                .all(|value| (-10.0..=10.0).contains(value))
                && (0.01..=10.0).contains(&self.travel)
                && (0.1..=600.0).contains(&self.period_seconds),
            "audio emitter position, travel, or period outside the supported range"
        );
        ensure!(
            (0.0..=1.0).contains(&self.gain),
            "audio gain must be in 0..=1"
        );
        Ok(())
    }

    pub(super) fn append_vertices(&self, view: View, seconds: f32, vertices: &mut Vec<Vertex>) {
        let center = Vec3::from_array(self.center);
        let rail = center - Vec3::Y * 0.42;
        let rail_color = [0.15, 0.26, 0.34, 1.0];
        marker(
            view,
            rail,
            Vec3::new(self.travel, 0.015, 0.025),
            rail_color,
            vertices,
        );
        for side in [-1.0, 0.0, 1.0] {
            marker(
                view,
                rail + Vec3::X * self.travel * side,
                Vec3::new(0.026, 0.077, 0.035),
                [0.34, 0.52, 0.60, 1.0],
                vertices,
            );
        }
        let listener = Vec3::from_array(Self::LISTENER_POSITION);
        let model =
            Mat4::from_scale_rotation_translation(Vec3::splat(0.22), Quat::IDENTITY, listener);
        materials::ball(view, model, [0.08, 0.74, 0.76, 1.0], vertices);
        let emitter = Vec3::from_array(self.position(seconds));
        let model =
            Mat4::from_scale_rotation_translation(Vec3::splat(0.32), Quat::IDENTITY, emitter);
        materials::ball(view, model, [1.0, 0.54, 0.10, 1.0], vertices);
    }
}

fn marker(view: View, center: Vec3, size: Vec3, color: [f32; 4], vertices: &mut Vec<Vertex>) {
    let start = vertices.len();
    let model = Mat4::from_scale_rotation_translation(size, Quat::IDENTITY, center);
    crate::geometry::cube(view.clip * model, vertices);
    for vertex in &mut vertices[start..] {
        vertex.color = color;
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::Extent;

    use crate::{Project, SceneRenderer};

    use super::*;

    #[test]
    fn showcase_audio_keeps_its_listener_fixed_and_moves_the_emitter() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let scene = project.scene_index(Some("spatial-audio"))?;
        let audio = project.scenes[scene].audio().unwrap();
        let path = project.audio_path(audio.asset()).unwrap();
        assert!(path.ends_with(Path::new("assets/audio/showcase-chime.wav")));
        assert_eq!(audio.position(0.0), [-2.15, 0.65, -0.75]);
        assert_eq!(audio.position(2.0), [2.15, 0.65, -0.75]);
        assert_eq!(audio.position(4.0), audio.position(0.0));

        let mut renderer = SceneRenderer::new(&project, scene)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let initial = renderer
            .frame(&project, extent, Duration::ZERO)?
            .vertices
            .to_vec();
        let shifted = renderer
            .frame(&project, extent, Duration::from_secs(2))?
            .vertices;
        let emitter_start = initial.len() - materials::SPHERE_VERTICES;
        for (index, (a, b)) in initial.iter().zip(shifted).enumerate() {
            if index < emitter_start {
                assert_eq!(a.clip_position, b.clip_position);
            } else {
                assert!(a.clip_position[0] < 0.0);
                assert!(b.clip_position[0] > 0.0);
                assert_eq!(a.clip_position[1..], b.clip_position[1..]);
            }
        }
        Ok(())
    }
}
