use anyhow::{Context, Result, ensure};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_rhi::{LightingFrame, LightingUniforms, LightingVertex};

use crate::{Project, ViewStyle, materials::View};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LightingEnvironment {
    #[default]
    Studio,
    Courtyard,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LightingView {
    #[default]
    Lit,
    Shadow,
    Normals,
    Linear,
    Environment,
}

impl LightingView {
    const fn code(self) -> f32 {
        match self {
            Self::Lit => 0.0,
            Self::Shadow => 1.0,
            Self::Normals => 2.0,
            Self::Linear => 3.0,
            Self::Environment => 4.0,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Lit => Self::Shadow,
            Self::Shadow => Self::Normals,
            Self::Normals => Self::Linear,
            Self::Linear => Self::Environment,
            Self::Environment => Self::Lit,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LightingOverrides {
    pub exposure_ev: Option<f32>,
    pub environment: Option<LightingEnvironment>,
    pub view: Option<LightingView>,
}

impl LightingOverrides {
    pub fn is_empty(self) -> bool {
        self.exposure_ev.is_none() && self.environment.is_none() && self.view.is_none()
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LightingScene {
    pub(super) asset: AssetId,
    exposure_ev: f32,
    #[serde(default)]
    environment: LightingEnvironment,
    sun_intensity: f32,
}

impl LightingScene {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            valid_exposure(self.exposure_ev) && (0.0..=100.0).contains(&self.sun_intensity),
            "lighting exposure or directional intensity is outside the supported range"
        );
        Ok(())
    }
}

pub(super) struct PreparedLighting {
    vertices: Vec<LightingVertex>,
    exposure_ev: f32,
    environment: LightingEnvironment,
    view: LightingView,
    sun_intensity: f32,
}

impl PreparedLighting {
    pub(super) fn new(project: &Project, scene: &LightingScene, style: ViewStyle) -> Result<Self> {
        let mesh_index = *project
            .mesh_ids
            .get(&scene.asset)
            .context("missing lighting mesh")?;
        let mesh = &project.meshes[mesh_index as usize];
        let mut vertices = Vec::new();
        floor(&mut vertices);
        sphere(
            &mut vertices,
            [-1.52, -0.35, 0.60],
            0.70,
            [0.83, 0.46, 0.20, 0.96],
            0.18,
        );
        sphere(
            &mut vertices,
            [1.50, -0.43, 0.45],
            0.62,
            [0.20, 0.68, 0.75, 0.06],
            0.62,
        );
        let delta = Vec3::from_array(mesh.bounds().max) - Vec3::from_array(mesh.bounds().min);
        let bottom =
            Vec3::from_array(mesh.bounds().min) + Vec3::new(delta.x / 2.0, 0.0, delta.z / 2.0);
        let longest = delta.max_element();
        ensure!(
            longest.is_finite() && longest > 1e-8,
            "lighting mesh must have a finite nonzero bounding extent"
        );
        let scale = 1.95 / longest;
        let rotation = Quat::from_rotation_y(0.44);
        let base = Vec3::new(0.0, -1.05, -0.70);
        for primitive in mesh.primitives() {
            for &index in &primitive.indices {
                let vertex = primitive.vertices[index as usize];
                let position =
                    base + rotation * ((Vec3::from_array(vertex.position) - bottom) * scale);
                let normal = (rotation * Vec3::from_array(vertex.normal)).normalize_or_zero();
                vertices.push(LightingVertex {
                    position: position.to_array(),
                    normal: normal.to_array(),
                    albedo_metallic: [
                        vertex.color[0],
                        vertex.color[1],
                        vertex.color[2],
                        primitive.material.metallic,
                    ],
                    roughness: primitive.material.roughness,
                });
            }
        }
        Ok(Self {
            vertices,
            exposure_ev: scene.exposure_ev,
            environment: scene.environment,
            view: if style == ViewStyle::WorldNormals {
                LightingView::Normals
            } else {
                LightingView::Lit
            },
            sun_intensity: scene.sun_intensity,
        })
    }

    pub(super) fn configure(&mut self, settings: LightingOverrides) -> Result<()> {
        if let Some(exposure) = settings.exposure_ev {
            ensure!(
                valid_exposure(exposure),
                "lighting exposure must be in -8..=8 EV"
            );
            self.exposure_ev = exposure;
        }
        if let Some(environment) = settings.environment {
            self.environment = environment;
        }
        if let Some(view) = settings.view {
            self.view = view;
        }
        Ok(())
    }

    pub(super) fn cycle_view(&mut self) {
        self.view = self.view.next();
    }

    pub(super) fn cycle_environment(&mut self) {
        self.environment = match self.environment {
            LightingEnvironment::Studio => LightingEnvironment::Courtyard,
            LightingEnvironment::Courtyard => LightingEnvironment::Studio,
        };
    }

    pub(super) fn adjust_exposure(&mut self, delta: f32) {
        if delta.is_finite() {
            self.exposure_ev = (self.exposure_ev + delta).clamp(-8.0, 8.0);
        }
    }

    pub(super) fn frame(&self, camera: View, elapsed_seconds: f32) -> LightingFrame<'_> {
        let (x, z) = (-0.78 + 0.75 * elapsed_seconds).sin_cos();
        let sun = Vec3::new(x, 1.0, z).normalize();
        let focus = Vec3::new(0.0, -0.55, 0.0);
        let light_view = Mat4::look_at_rh(focus + sun * 10.0, focus, Vec3::Y);
        let light_projection = Mat4::orthographic_rh(-5.0, 5.0, -5.0, 5.0, 24.0, 0.1);
        LightingFrame {
            vertices: &self.vertices,
            uniforms: LightingUniforms {
                camera_matrix: camera.clip.to_cols_array_2d(),
                light_matrix: (light_projection * light_view).to_cols_array_2d(),
                eye: camera
                    .eye
                    .extend(if camera.orthographic { 1.0 } else { 0.0 })
                    .to_array(),
                sun: sun.extend(self.sun_intensity).to_array(),
                settings: [
                    self.exposure_ev,
                    if self.environment == LightingEnvironment::Studio {
                        0.0
                    } else {
                        1.0
                    },
                    self.view.code(),
                    0.0,
                ],
            },
        }
    }
}

fn valid_exposure(value: f32) -> bool {
    (-8.0..=8.0).contains(&value)
}

fn sphere(
    vertices: &mut Vec<LightingVertex>,
    center: [f32; 3],
    radius: f32,
    material: [f32; 4],
    roughness: f32,
) {
    let center = Vec3::from_array(center);
    vertices.extend(
        crate::materials::SPHERE
            .iter()
            .map(|&normal| LightingVertex {
                position: (center + normal * radius).to_array(),
                normal: normal.to_array(),
                albedo_metallic: material,
                roughness,
            }),
    );
}

fn floor(vertices: &mut Vec<LightingVertex>) {
    let mut tile = |x: f32, z: f32, color, metallic: f32| {
        for position in [
            [x, -1.05, z],
            [x, -1.05, z + 0.8],
            [x + 0.8, -1.05, z + 0.8],
            [x, -1.05, z],
            [x + 0.8, -1.05, z + 0.8],
            [x + 0.8, -1.05, z],
        ] {
            let [r, g, b] = color;
            vertices.push(LightingVertex {
                position,
                normal: [0.0, 1.0, 0.0],
                albedo_metallic: [r, g, b, metallic],
                roughness: 0.88,
            });
        }
    };
    for z in 0..6 {
        for x in 0..8 {
            let color = match (x, z) {
                (0 | 7, _) | (_, 0 | 5) => [0.095, 0.14, 0.19],
                _ if (x + z) % 2 == 0 => [0.28, 0.34, 0.39],
                _ => [0.24, 0.29, 0.34],
            };
            tile(-3.2 + x as f32 * 0.8, -2.4 + z as f32 * 0.8, color, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::Extent;

    use super::*;
    use crate::SceneRenderer;

    #[test]
    fn moving_sun_and_overrides_reuse_the_same_world_geometry() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("hdr-lighting"))?;
        let mut scene = SceneRenderer::new(&project, index)?;
        let sample = |scene: &mut SceneRenderer, seconds| -> Result<_> {
            let frame = scene.frame_at_current_pose(
                &project,
                Extent {
                    width: 960,
                    height: 600,
                },
                Duration::from_secs(seconds),
            )?;
            frame.with_frame(None, |frame| {
                frame.validate()?;
                let lighting = frame.lighting.context("missing scene lighting")?;
                Ok((
                    lighting.uniforms,
                    lighting.vertices.as_ptr(),
                    lighting.vertices.len(),
                ))
            })
        };
        let (initial, geometry, count) = sample(&mut scene, 0)?;
        scene.configure_lighting(LightingOverrides {
            exposure_ev: Some(1.0),
            environment: Some(LightingEnvironment::Courtyard),
            view: Some(LightingView::Shadow),
        })?;
        let (advanced, current, current_count) = sample(&mut scene, 2)?;
        assert_eq!((current, current_count), (geometry, count));
        assert_eq!(advanced.camera_matrix, initial.camera_matrix);
        assert_ne!(advanced.light_matrix, initial.light_matrix);
        assert_eq!(advanced.settings, [1.0, 1.0, 1.0, 0.0]);
        Ok(())
    }
}
