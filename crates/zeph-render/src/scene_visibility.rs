use std::time::Duration;

use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_rhi::{
    Extent, IndexedTransparency, MAX_RESIDENT_VISIBILITY_INSTANCES, ResidentVisibilityInstances,
    VisibilityFrame, VisibilityInstance, VisibilityLod, VisibilityMesh, VisibilityView,
};

use crate::{
    Project,
    material_library::SurfaceMaterial,
    materials::{View, mesh_normalization},
    presenter::SurfaceRange,
};

mod lod_report;
mod materials;
mod mixed;
mod motion;

pub use lod_report::IndexedLodReport;
use motion::{BatchMotion, TranslationAnimation};

const SIDE: usize = 10;
const PALETTE: [[f32; 4]; 5] = [
    [0.12, 0.77, 0.76, 1.0],
    [0.28, 0.42, 0.91, 1.0],
    [0.93, 0.39, 0.64, 1.0],
    [0.99, 0.65, 0.24, 1.0],
    [0.39, 0.83, 0.55, 1.0],
];

static GRID: [VisibilityInstance; SIDE * SIDE] = {
    let mut instances = [const {
        VisibilityInstance {
            center_half_size: [0.0; 4],
            color: [0.0; 4],
        }
    }; SIDE * SIDE];
    let mut index = 0;
    while index < instances.len() {
        let row = index / SIDE;
        let column = index % SIDE;
        let half_size = 0.19 + ((row * 3 + column * 2) % 5) as f32 * 0.04;
        instances[index] = VisibilityInstance {
            center_half_size: [
                (column as f32 - 4.5) * 0.90,
                half_size,
                (row as f32 - 4.5) * 0.90,
                half_size,
            ],
            color: PALETTE[(row / 2 + column / 2) % PALETTE.len()],
        };
        index += 1;
    }
    instances
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityTransparency {
    #[default]
    Sorted,
    Weighted,
}

impl VisibilityTransparency {
    fn is_sorted(&self) -> bool {
        *self == Self::Sorted
    }
}

impl From<VisibilityTransparency> for IndexedTransparency {
    fn from(mode: VisibilityTransparency) -> Self {
        match mode {
            VisibilityTransparency::Sorted => Self::Sorted,
            VisibilityTransparency::Weighted => Self::Weighted,
        }
    }
}

impl From<IndexedTransparency> for VisibilityTransparency {
    fn from(mode: IndexedTransparency) -> Self {
        match mode {
            IndexedTransparency::Sorted => Self::Sorted,
            IndexedTransparency::Weighted => Self::Weighted,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MeshGrid {
    pub(super) mesh: AssetId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) additional_meshes: Vec<AssetId>,
    pub(super) side: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) cooked_materials: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) lods: bool,
    #[serde(default, skip_serializing_if = "VisibilityTransparency::is_sorted")]
    pub(super) transparency: VisibilityTransparency,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    orbit_radians_per_second: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    translation_animation: Option<TranslationAnimation>,
}

impl MeshGrid {
    pub(super) fn mesh_ids(&self) -> impl Iterator<Item = &AssetId> {
        std::iter::once(&self.mesh).chain(&self.additional_meshes)
    }

    pub(super) fn instance_count(&self) -> usize {
        usize::from(self.side).pow(2)
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.side > 0 && self.instance_count() <= MAX_RESIDENT_VISIBILITY_INSTANCES,
            "mesh visibility grid side must be in 1..=256"
        );
        if !self.additional_meshes.is_empty() {
            mixed::validate_grid(self)?;
        }
        ensure!(
            self.orbit_radians_per_second
                .is_none_or(|rate| rate.abs() <= std::f32::consts::TAU),
            "mesh visibility orbit rate must be finite and at most one revolution per second"
        );
        if let Some(animation) = self.translation_animation {
            animation.validate()?;
        }
        Ok(())
    }

    pub(super) fn orbit_at(&self, elapsed: Duration) -> f32 {
        let rate = f64::from(self.orbit_radians_per_second.unwrap_or_default());
        (elapsed.as_secs_f64() * rate % std::f64::consts::TAU) as f32
    }
}

pub(super) struct MeshBatch {
    geometry: BatchGeometry,
    instances: ResidentVisibilityInstances,
    motion: Option<BatchMotion>,
}

struct BatchGeometry {
    mesh: VisibilityMesh,
    materials: Vec<SurfaceMaterial>,
    ranges: Vec<SurfaceRange>,
}

impl MeshBatch {
    pub(super) fn new(project: &Project, grid: &MeshGrid) -> Result<Self> {
        if !grid.additional_meshes.is_empty() {
            return mixed::batch(project, grid);
        }
        let index = project
            .mesh_ids
            .get(&grid.mesh)
            .context("visibility mesh is not loaded")?;
        let geometry = BatchGeometry::new(
            project,
            *index as usize,
            grid.instance_count(),
            grid.cooked_materials,
            grid.lods,
        )?;
        let side = usize::from(grid.side);
        let center = (f32::from(grid.side) - 1.0) * 0.5;
        let instances = (0..side)
            .flat_map(|row| (0..side).map(move |column| grid.instance(center, row, column)))
            .collect();
        let (instances, motion) = if let Some(animation) = grid.translation_animation {
            let base = ResidentVisibilityInstances::new_moving(instances)?;
            let negative_slots = (0..grid.instance_count())
                .map(|index| !(index / side + index % side).is_multiple_of(2));
            let (origin, motion) = BatchMotion::new(animation, &base, negative_slots)?;
            (origin, Some(motion))
        } else {
            let instances = if grid.lods {
                ResidentVisibilityInstances::new_moving(instances)?
            } else {
                ResidentVisibilityInstances::new(instances)?
            };
            (instances, None)
        };
        Ok(Self {
            geometry,
            instances,
            motion,
        })
    }

    pub(super) fn sample(&mut self, elapsed: Duration) -> Result<()> {
        if let Some(motion) = &mut self.motion
            && let Some(instances) = motion.sample(elapsed)?
        {
            self.instances = instances;
        }
        Ok(())
    }

    pub(super) fn surface_data(&self) -> Option<(&[SurfaceMaterial], &[SurfaceRange])> {
        self.geometry.mesh.material_vertices().map(|_| {
            (
                self.geometry.materials.as_slice(),
                self.geometry.ranges.as_slice(),
            )
        })
    }

    pub(super) fn caster_bounds(&self) -> [Vec3; 2] {
        let (instances, margin) = self
            .motion
            .as_ref()
            .map_or((&self.instances, Vec3::ZERO), BatchMotion::caster_envelope);
        let [min, max] = instances.as_slice().iter().fold(
            [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)],
            |[min, max], instance| {
                let [x, y, z, half_size] = instance.center_half_size;
                let center = Vec3::new(x, y, z);
                let half_size = Vec3::splat(half_size);
                [min.min(center - half_size), max.max(center + half_size)]
            },
        );
        [min - margin, max + margin]
    }
}

impl MeshGrid {
    fn instance(&self, center: f32, row: usize, column: usize) -> VisibilityInstance {
        let midpoint = i32::from(self.side / 2);
        let z = row as i32 - midpoint;
        let x = column as i32 - midpoint;
        let half_size = 0.21 + (z * 3 + x * 2).rem_euclid(5) as f32 * 0.033;
        let color = (z.div_euclid(4) + x.div_euclid(3)).rem_euclid(PALETTE.len() as i32);
        VisibilityInstance {
            center_half_size: [
                (column as f32 - center) * 0.90,
                half_size * 0.75,
                (row as f32 - center) * 0.90,
                half_size,
            ],
            color: if self.cooked_materials {
                [1.0; 4]
            } else {
                PALETTE[color as usize]
            },
        }
    }
}

impl BatchGeometry {
    fn new(
        project: &Project,
        index: usize,
        instance_count: usize,
        cooked: bool,
        use_lods: bool,
    ) -> Result<Self> {
        let geometry_at = |index| {
            if cooked {
                materials::geometry(project, index, instance_count)
            } else {
                shaded_geometry(&project.meshes[index])
            }
        };
        let mut geometry = geometry_at(index)?;
        if use_lods {
            let source = &project.meshes[index];
            ensure!(
                !source.lods().is_empty(),
                "indexed LOD requires a mesh cooked with detail levels"
            );
            let (_, scale) = mesh_normalization(source);
            let levels = source
                .lods()
                .iter()
                .zip(project.mesh_lods[index].meshes())
                .map(|(lod, variant)| {
                    let variant = geometry_at(variant as usize)?;
                    let draw_counts = variant.draw_counts();
                    Ok(VisibilityLod {
                        mesh: variant.mesh,
                        error: lod.error * scale * 0.75,
                        draw_counts,
                    })
                })
                .collect::<Result<_>>()?;
            let counts = geometry.draw_counts();
            geometry.mesh = geometry.mesh.with_lods(counts, levels)?;
        }
        Ok(geometry)
    }

    fn draw_counts(&self) -> Vec<u32> {
        if self.ranges.is_empty() {
            vec![self.mesh.indices().len() as u32]
        } else {
            self.ranges
                .iter()
                .map(|range| range.end - range.start)
                .collect()
        }
    }
}

fn shaded_geometry(mesh: &zeph_asset::Mesh) -> Result<BatchGeometry> {
    let (center, scale) = mesh_normalization(mesh);
    let sun = Vec3::new(-0.41, 0.83, 0.38).normalize();
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for primitive in mesh.primitives() {
        let offset = vertices.len();
        ensure!(
            offset + primitive.vertices.len() <= usize::from(u16::MAX) + 1,
            "visibility mesh exceeds the 16-bit vertex index limit"
        );
        vertices.extend(primitive.vertices.iter().map(|vertex| {
            let position = (Vec3::from_array(vertex.position) - center) * (scale * 0.75);
            let normal = Vec3::from_array(vertex.normal).normalize_or_zero();
            let shade = 0.45 + 0.55 * normal.dot(sun).clamp(0.0, 1.0);
            [position.x, position.y, position.z, shade]
        }));
        indices.extend(
            primitive
                .indices
                .iter()
                .map(|index| (offset + *index as usize) as u16),
        );
    }
    Ok(BatchGeometry {
        mesh: VisibilityMesh::new(vertices, indices)?,
        materials: Vec::new(),
        ranges: Vec::new(),
    })
}

pub(super) fn frame(
    camera: View,
    extent: Extent,
    batch: Option<&MeshBatch>,
    mode: VisibilityTransparency,
) -> Result<VisibilityFrame<'_>> {
    let eye = camera
        .eye
        .extend(if camera.orthographic { 0.0 } else { 1.0 });
    let view = VisibilityView::with_eye(camera.clip.to_cols_array_2d(), eye.to_array())?;
    Ok(match batch {
        Some(batch) => VisibilityFrame::with_mesh(view, &batch.geometry.mesh, &batch.instances)
            .with_lod_extent(extent)
            .with_transparency(mode.into()),
        None => VisibilityFrame::new(view, &GRID),
    })
}

pub(super) use materials::validate_mesh;
pub(super) use mixed::validate_meshes;

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::Extent;

    use super::*;
    use crate::{
        Project, SceneRenderer, SceneTextureCache,
        editing::{EditCommand, EditSession},
    };

    #[test]
    fn grid_submits_all_instances_and_uses_the_active_frustum() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("visibility-grid"))?;
        let mut renderer = SceneRenderer::new(&project, index)?;
        let landscape = Extent {
            width: 960,
            height: 600,
        };
        let portrait = Extent {
            width: 600,
            height: 960,
        };
        let sample = |renderer: &mut SceneRenderer, extent| {
            renderer
                .frame(&project, extent, Duration::ZERO)?
                .with_frame(None, |frame| {
                    frame.validate()?;
                    assert!(frame.vertices.is_empty());
                    assert!(frame.draws.is_empty());
                    let visibility = frame.visibility.unwrap();
                    assert_eq!(visibility.instances().len(), 100);
                    assert_eq!(visibility.instances().as_ptr(), GRID.as_ptr());
                    Ok(visibility
                        .instances()
                        .iter()
                        .map(|instance| visibility.view.contains(instance))
                        .collect::<Vec<_>>())
                })
        };
        let initial = sample(&mut renderer, landscape)?;
        assert!(initial.contains(&true) && initial.contains(&false));
        assert_ne!(initial, sample(&mut renderer, portrait)?);
        renderer.orbit(0.65, -0.15);
        let orbited = sample(&mut renderer, landscape)?;
        assert_ne!(initial, orbited);
        renderer.zoom(-0.9);
        let zoomed = sample(&mut renderer, landscape)?;
        assert_ne!(orbited, zoomed);
        renderer.toggle_projection();
        let perspective = sample(&mut renderer, landscape)?;
        assert!(perspective.contains(&true) && perspective.contains(&false));
        assert_ne!(zoomed, perspective);
        renderer
            .frame(&project, Extent::default(), Duration::ZERO)?
            .with_frame(None, |frame| {
                frame.validate()?;
                assert!(frame.visibility.is_none());
                Ok(())
            })
    }

    #[test]
    fn cooked_grid_reuses_the_mesh_and_instance_storage_across_camera_updates() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("cooked-mesh-visibility"))?;
        let definition = &project.scenes[index];
        let asset = definition.mesh_ids().next().unwrap();
        let cooked = &project.meshes[project.mesh_ids[asset] as usize];
        let expected_indices = cooked
            .primitives()
            .iter()
            .map(|p| p.indices.len())
            .sum::<usize>();
        let mut renderer = SceneRenderer::new(&project, index)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let sample = |renderer: &mut SceneRenderer| {
            renderer
                .frame(&project, extent, Duration::ZERO)?
                .with_frame(None, |frame| {
                    frame.validate()?;
                    assert!(frame.vertices.is_empty() && frame.draws.is_empty());
                    let batch = frame.visibility.unwrap();
                    let mesh = batch.mesh().unwrap();
                    let resident = batch.resident_instances().unwrap();
                    assert_eq!(batch.instances().len(), 128 * 128);
                    assert_eq!(mesh.indices().len(), expected_indices);
                    let mut visible = Vec::new();
                    batch.view.select(batch.instances(), &mut visible);
                    assert!(visible.len() < batch.instances().len());
                    assert!(visible.len() * expected_indices > zeph_rhi::MAX_VERTICES);
                    Ok((mesh.clone(), resident.clone(), visible))
                })
        };
        let (mesh, residents, initial) = sample(&mut renderer)?;
        renderer.orbit(0.35, -0.19);
        renderer.zoom(-1.0);
        let (moved_mesh, moved_residents, moved) = sample(&mut renderer)?;
        assert!(mesh.same_allocation(&moved_mesh));
        assert!(residents.same_allocation(&moved_residents));
        assert_ne!(initial, moved);
        Ok(())
    }

    #[test]
    fn indexed_material_edit_preserves_culling_and_cooked_bindings() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut edits = EditSession::load(&path)?;
        let id = "indexed-textured-materials";
        let index = edits.project().scene_index(Some(id))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let sample = |project: &Project, textured| {
            let mut renderer = SceneRenderer::new(project, index)?;
            let mut textures = SceneTextureCache::default();
            let mut handles = zeph_rhi::TextureSlots::default();
            renderer.prepare_textures(project, &mut textures, |_| Ok(handles.insert(())))?;
            renderer
                .frame(project, extent, Duration::ZERO)?
                .with_textures(&textures, None, |frame| {
                    frame.validate()?;
                    let batch = frame.visibility.context("missing indexed submission")?;
                    let mesh = batch.mesh().context("missing indexed mesh")?;
                    assert!(frame.vertices.is_empty());
                    if textured {
                        assert_eq!(frame.draws.len(), 3);
                        assert_eq!(frame.draws[0].vertex_count, 12);
                        assert_eq!(frame.draws[1].alpha, zeph_rhi::AlphaMode::Mask);
                        assert_eq!(frame.draws[1].first_vertex, 12);
                        let vertices = mesh
                            .material_vertices()
                            .context("missing material vertices")?;
                        assert_eq!(vertices.len(), 16);
                        assert_eq!(vertices[12].surface[3], 2.0);
                        assert!(vertices.iter().any(|vertex| {
                            vertex.tangent[3].abs() == 1.0
                                && vertex.uv != vertex.metal_normal_uv[..2]
                        }));
                        let (textures, samplers) = frame.draws[0]
                            .lighting_material_bindings()
                            .context("missing fully bound material")?;
                        assert_ne!(textures[0], textures[1]);
                        assert_eq!(
                            samplers[2].address_u,
                            zeph_rhi::TextureAddressMode::MirrorRepeat
                        );
                    } else {
                        assert!(mesh.material_vertices().is_none() && frame.draws.is_empty());
                    }
                    let mut visible = Vec::new();
                    batch.view.select(batch.instances(), &mut visible);
                    Ok(visible)
                })
        };
        let initial = sample(edits.project(), true)?;
        assert!(!initial.is_empty());
        edits.execute(EditCommand::SetVisibilityMaterials {
            scene: id.into(),
            cooked_materials: false,
        })?;
        assert_eq!(sample(edits.project(), false)?, initial);
        assert!(edits.is_dirty());
        edits.execute(EditCommand::Undo {})?;
        assert!(!edits.is_dirty());
        assert_eq!(sample(edits.project(), true)?, initial);
        let project = edits.project();
        let blended =
            &project.meshes[project.mesh_ids[&AssetId::parse("mesh/mixed-uv-panel")?] as usize];
        validate_mesh(blended, 128 * 128)?;
        Ok(())
    }

    #[test]
    fn indexed_hdr_uses_the_same_visible_ids_and_rejects_shaded_geometry() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut edits = EditSession::load(&path)?;
        let id = "indexed-hdr-workshop";
        let index = edits.project().scene_index(Some(id))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let sample = |project: &Project, hdr: bool| -> Result<_> {
            let mut renderer = SceneRenderer::new(project, index)?;
            let mut textures = SceneTextureCache::default();
            let mut handles = zeph_rhi::TextureSlots::default();
            renderer.prepare_textures(project, &mut textures, |_| Ok(handles.insert(())))?;
            Ok([Duration::ZERO, Duration::from_secs(8)].map(|elapsed| {
                renderer
                    .frame(project, extent, elapsed)?
                    .with_textures(&textures, None, |frame| {
                        frame.validate()?;
                        assert!(frame.vertices.is_empty());
                        assert_eq!(frame.draws.len(), 3);
                        assert_eq!(frame.draws[1].alpha, zeph_rhi::AlphaMode::Mask);
                        assert_eq!(frame.lighting.is_some(), hdr);
                        if let Some(lighting) = frame.lighting {
                            assert!(lighting.vertices.is_empty());
                            assert!(lighting.uses_cascaded_shadows());
                            assert!(lighting.uses_ao() && lighting.uses_bloom());
                            assert_eq!(lighting.local_shadow_face_count(), 1);
                            let mut mismatched = frame;
                            mismatched.lighting.as_mut().unwrap().uniforms.camera_matrix[3][0] +=
                                1.0;
                            assert!(mismatched.validate().is_err());
                        }
                        let batch = frame.visibility.context("missing indexed submission")?;
                        let mut visible = Vec::new();
                        batch.view.select(batch.instances(), &mut visible);
                        Ok::<_, anyhow::Error>(visible)
                    })
            }))
        };
        let [before, moved] = sample(edits.project(), true)?;
        let (before, moved) = (before?, moved?);
        assert_ne!(before, moved);
        let disable_materials = || EditCommand::SetVisibilityMaterials {
            scene: id.into(),
            cooked_materials: false,
        };
        assert!(edits.execute(disable_materials()).is_err());
        assert!(!edits.is_dirty());
        let hdr = edits.project().scenes[index].hdr().cloned().map(Box::new);
        edits.execute(EditCommand::SetEntityHdr {
            scene: id.into(),
            hdr: None,
        })?;
        let [before_off, moved_off] = sample(edits.project(), false)?;
        assert_eq!(before_off?, before);
        assert_eq!(moved_off?, moved);
        edits.execute(disable_materials())?;
        assert!(
            edits
                .execute(EditCommand::SetEntityHdr {
                    scene: id.into(),
                    hdr
                })
                .is_err()
        );
        edits.execute(EditCommand::Undo {})?;
        edits.execute(EditCommand::Undo {})?;
        assert!(!edits.is_dirty());
        Ok(())
    }

    #[test]
    fn indexed_glass_preserves_adjacent_blend_primitive_boundaries() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = Project::load(&path)?;
        let index = project.scene_index(Some("indexed-glass-workshop"))?;
        let mut renderer = SceneRenderer::new(&project, index)?;
        let mut cache = SceneTextureCache::default();
        let mut handles = zeph_rhi::TextureSlots::default();
        renderer.prepare_textures(&project, &mut cache, |_| Ok(handles.insert(())))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        renderer
            .frame(&project, extent, Duration::ZERO)?
            .with_textures(&cache, None, |frame| {
                frame.validate()?;
                assert!(frame.visibility.is_some() && frame.lighting.is_some());
                assert_eq!(
                    frame.visibility.unwrap().transparency(),
                    IndexedTransparency::Sorted
                );
                assert_eq!(
                    frame
                        .draws
                        .iter()
                        .map(|draw| draw.alpha)
                        .collect::<Vec<_>>(),
                    [
                        zeph_rhi::AlphaMode::Opaque,
                        zeph_rhi::AlphaMode::Mask,
                        zeph_rhi::AlphaMode::Blend,
                        zeph_rhi::AlphaMode::Blend,
                        zeph_rhi::AlphaMode::Blend
                    ]
                );
                assert_eq!(frame.draws[3].texture, frame.draws[4].texture);
                let mut blend = zeph_rhi::IndexedBlend::default();
                blend.prepare(frame)?;
                assert!(!blend.instances().is_empty());
                assert_eq!(blend.instances().len() % 3, 0);
                assert!(
                    blend
                        .runs()
                        .iter()
                        .all(|run| (2..=4).contains(&run.draw_index))
                );
                Ok(())
            })
    }

    #[test]
    fn indexed_transparency_edits_update_the_existing_renderer_and_undo() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut edits = EditSession::load(&path)?;
        let id = "crossing-glass-workshop";
        let index = edits.project().scene_index(Some(id))?;
        let mut renderer = SceneRenderer::new(edits.project(), index)?;
        let mut textures = SceneTextureCache::default();
        let mut handles = zeph_rhi::TextureSlots::default();
        renderer.prepare_textures(edits.project(), &mut textures, |_| Ok(handles.insert(())))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let mode = |renderer: &mut SceneRenderer, edits: &EditSession| {
            renderer
                .frame(edits.project(), extent, Duration::ZERO)?
                .with_textures(&textures, None, |frame| {
                    frame.validate()?;
                    assert_eq!(
                        frame
                            .draws
                            .iter()
                            .filter(|draw| draw.alpha == zeph_rhi::AlphaMode::Blend)
                            .count(),
                        2
                    );
                    Ok(frame
                        .visibility
                        .context("missing indexed mesh")?
                        .transparency())
                })
        };
        assert_eq!(mode(&mut renderer, &edits)?, IndexedTransparency::Weighted);
        edits.execute(EditCommand::SetVisibilityTransparency {
            scene: id.into(),
            transparency: VisibilityTransparency::Sorted,
        })?;
        assert!(edits.is_dirty());
        assert_eq!(mode(&mut renderer, &edits)?, IndexedTransparency::Sorted);
        edits.execute(EditCommand::Undo {})?;
        assert!(!edits.is_dirty());
        assert_eq!(mode(&mut renderer, &edits)?, IndexedTransparency::Weighted);
        Ok(())
    }
}
