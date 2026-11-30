use glam::{Mat4, Vec3};
use serde::Serialize;
use zeph_asset::Mesh;
use zeph_rhi::Extent;
use zeph_scene::{DrawInstance, EntityId, Visual};

use crate::{Project, materials};

use super::SceneRenderer;

const PIXEL_ERROR: f32 = 1.0;

#[derive(Debug, Default)]
pub(crate) struct MeshLods {
    levels: Box<[Level]>,
    half_size: Vec3,
    triangles: usize,
}

#[derive(Debug)]
struct Level {
    mesh: u32,
    error: f32,
    triangles: usize,
    number: u8,
}

#[derive(Clone, Copy, Serialize)]
pub struct MeshLodReport<'a> {
    pub entity: Option<&'a str>,
    pub level: u8,
    pub triangles: usize,
    pub base_triangles: usize,
}

pub(super) struct Sample {
    entity: EntityId,
    level: u8,
    triangles: usize,
    base_triangles: usize,
}

impl MeshLods {
    pub(crate) fn new(mesh: &Mesh, base: u32) -> Self {
        if mesh.lods().is_empty() {
            return Self::default();
        }
        let (_, scale) = materials::mesh_normalization(mesh);
        let bounds = mesh.bounds();
        Self {
            half_size: (Vec3::from_array(bounds.max) - Vec3::from_array(bounds.min))
                * (0.5 * scale),
            triangles: mesh.primitives().iter().map(|p| p.indices.len() / 3).sum(),
            levels: mesh
                .lods()
                .iter()
                .enumerate()
                .map(|(index, level)| Level {
                    mesh: base + 1 + index as u32,
                    error: level.error * scale,
                    triangles: level.indices.iter().map(|indices| indices.len() / 3).sum(),
                    number: (index + 1) as u8,
                })
                .collect(),
        }
    }

    pub(crate) fn meshes(&self) -> impl Iterator<Item = u32> + '_ {
        self.levels.iter().map(|level| level.mesh)
    }

    fn select(&self, clip_from_local: Mat4, extent: Extent) -> Option<&Level> {
        let pixel_scale = projected_scale(clip_from_local, self.half_size, extent)?;
        self.levels
            .iter()
            .rev()
            .find(|level| level.error * pixel_scale <= PIXEL_ERROR)
    }
}

pub(super) fn select(
    project: &Project,
    mut instance: DrawInstance,
    clip: Mat4,
    extent: Extent,
    samples: &mut Vec<Sample>,
) -> DrawInstance {
    let (mesh, material) = match instance.visual {
        Visual::Mesh(mesh) => (mesh, None),
        Visual::MaterialMesh { mesh, material } => (mesh, Some(material)),
        _ => return instance,
    };
    let Some(lods) = project
        .mesh_lods
        .get(mesh as usize)
        .filter(|lods| !lods.levels.is_empty())
    else {
        return instance;
    };
    let mut sample = Sample {
        entity: instance.entity,
        level: 0,
        triangles: lods.triangles,
        base_triangles: lods.triangles,
    };
    if let Some(level) = lods.select(clip * instance.transform, extent) {
        instance.visual =
            material.map_or(Visual::Mesh(level.mesh), |material| Visual::MaterialMesh {
                mesh: level.mesh,
                material,
            });
        sample.level = level.number;
        sample.triangles = level.triangles;
    }
    samples.push(sample);
    instance
}

pub(super) fn projected_scale(clip: Mat4, half: Vec3, extent: Extent) -> Option<f32> {
    if !clip.is_finite() {
        return None;
    }
    let center = clip.w_axis;
    let depth = clip.row(3).truncate();
    let near_w = center.w - depth.abs().dot(half);
    if near_w <= f32::EPSILON {
        return None;
    }
    // Bound the derivative of x/w and y/w over the local bounds, including off-axis perspective.
    let scale = |row: Vec3, center: f32, pixels: u32| {
        let numerator = center.abs() + row.abs().dot(half);
        (row.length() + numerator * depth.length() / near_w) * (0.5 * pixels as f32 / near_w)
    };
    let pixels = scale(clip.row(0).truncate(), center.x, extent.width).max(scale(
        clip.row(1).truncate(),
        center.y,
        extent.height,
    ));
    pixels.is_finite().then_some(pixels)
}

impl SceneRenderer {
    pub fn mesh_lod_reports(&self) -> impl Iterator<Item = MeshLodReport<'_>> {
        self.mesh_lod_samples.iter().map(|sample| MeshLodReport {
            entity: self
                .authored_geometry
                .as_ref()
                .and_then(|geometry| geometry.name(sample.entity)),
            level: sample.level,
            triangles: sample.triangles,
            base_triangles: sample.base_triangles,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use anyhow::{Context, Result};
    use zeph_rhi::MotionVertex;

    use crate::{EditorCamera, Geometry, MotionHistory};

    use super::*;

    const SIZE: Extent = Extent {
        width: 960,
        height: 600,
    };

    fn sample(
        renderer: &mut SceneRenderer,
        project: &Project,
        camera: &EditorCamera,
        history: &mut MotionHistory,
    ) -> Result<(u8, usize, Vec<MotionVertex>)> {
        let (_, motion) = renderer.frame_at_current_pose_with_motion(
            project,
            SIZE,
            Duration::ZERO,
            Some(camera),
            history,
        )?;
        let motion = motion.context("missing material motion")?;
        let vertices = motion
            .hdr
            .map_or(motion.vertices, |hdr| hdr.materials)
            .to_vec();
        let lod = renderer.mesh_lod_reports().next().context("missing LOD")?;
        assert_eq!(lod.entity, Some("middle-panel"));
        assert_eq!(lod.base_triangles, 288);
        assert_eq!(vertices.len(), lod.triangles * 3);
        let pick = renderer
            .authored_pick_frame(SIZE)
            .context("missing pick frame")?;
        assert_eq!(pick.pick([480.0, 300.0]), Some("middle-panel"));
        Ok((lod.level, lod.triangles, vertices))
    }

    #[test]
    fn lod_switches_preserve_picking_and_restart_material_motion() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut project = Project::load(&root)?;
        let index = project.scene_index(Some("mesh-lod-gallery"))?;
        let Geometry::Entities(definition) = &mut project.scenes[index].geometry else {
            anyhow::bail!("missing LOD gallery entities");
        };
        definition
            .entities
            .retain(|entity| entity.id == "middle-panel");

        for hdr in [true, false] {
            if !hdr {
                project.scenes[index].hdr = None;
            }
            let mut camera = EditorCamera::for_scene(&project.scenes[index]);
            camera.frame_selection(&project, index, &["middle-panel".into()], SIZE)?;
            let mut renderer = SceneRenderer::new(&project, index)?;
            let mut history = MotionHistory::default();
            let (level, triangles, _) = sample(&mut renderer, &project, &camera, &mut history)?;
            assert_eq!((level, triangles), (0, 288));
            history.commit();

            camera.dolly(-12.0)?;
            let (level, triangles, switched) =
                sample(&mut renderer, &project, &camera, &mut history)?;
            assert!(level > 0 && triangles < 288);
            assert!(switched.iter().all(|vertex| vertex.history_valid == 0));
            history.commit();

            camera.dolly(-0.2)?;
            let (next_level, _, stable) = sample(&mut renderer, &project, &camera, &mut history)?;
            assert_eq!(next_level, level);
            assert!(stable.iter().zip(&switched).all(|(new, old)| {
                new.history_valid == 1 && new.previous_clip == old.current_clip
            }));
        }
        Ok(())
    }

    #[test]
    fn projected_error_accounts_for_viewport_and_near_eye_bounds() {
        let half = Vec3::splat(1.0);
        let larger = Extent {
            width: 1920,
            height: 1200,
        };
        assert_eq!(projected_scale(Mat4::IDENTITY, half, SIZE), Some(480.0));
        assert_eq!(projected_scale(Mat4::IDENTITY, half, larger), Some(960.0));
        let perspective = Mat4::perspective_rh(0.8, 1.6, 0.1, 100.0);
        assert!(projected_scale(perspective, half, SIZE).is_none());
        let scale = |z| {
            projected_scale(
                perspective * Mat4::from_translation(Vec3::new(0.0, 0.0, z)),
                half,
                SIZE,
            )
        };
        assert!(scale(-3.0).unwrap() > scale(-10.0).unwrap());
    }
}
