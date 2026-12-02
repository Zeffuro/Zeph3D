use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use zeph_asset::AssetId;
use zeph_rhi::{Extent, VisibilityInstance, VisibilityMesh};

use crate::{Project, SceneRenderer};

use super::{SceneFrame, SurfaceKind};

mod footprint;
use footprint::DrawFootprint;

#[derive(Default)]
pub struct IndexedTextureDemand {
    mesh: Option<VisibilityMesh>,
    draws: Vec<Option<DrawFootprint>>,
}

impl SceneRenderer {
    pub fn texture_mip_candidates<'a>(
        &'a self,
        project: &'a Project,
    ) -> Option<HashSet<&'a AssetId>> {
        let batch = self.authored_indexed.as_ref()?;
        if batch.has_skins() {
            return None;
        }
        let lighting = self.lighting.as_ref()?;
        let scene = &project.scenes[self.scene];
        if scene.hdr()?.radiance_cascades.is_some() {
            return None;
        }
        let mut pinned: HashSet<_> = scene
            .texture_id()
            .into_iter()
            .chain(scene.environment_asset())
            .chain(
                self.terrain
                    .iter()
                    .filter_map(crate::terrain::TerrainMesh::surface)
                    .flat_map(crate::terrain::TerrainSurface::texture_ids),
            )
            .chain(self.runtime_ui.iter().flat_map(|ui| ui.image_textures()))
            .chain(self.decals.iter().flat_map(|decals| decals.textures()))
            .chain(
                self.surfaces
                    .sprites
                    .iter()
                    .flat_map(|sprite| sprite.texture_ids()),
            )
            .chain(
                lighting
                    .material_mesh
                    .materials
                    .iter()
                    .flat_map(|surface| surface.definition.texture_ids()),
            )
            .collect();
        let mut candidates = HashSet::new();
        for surface in &batch.materials {
            let material = &surface.definition;
            for (index, (_, id, _)) in material.texture_roles().into_iter().enumerate() {
                if let Some(id) = id {
                    if !surface.uses_mipmaps(index)
                        || (index == 0 && material.alpha_mode.is_masked())
                    {
                        pinned.insert(id);
                    }
                    candidates.insert(id);
                }
            }
        }
        candidates.retain(|id| !pinned.contains(id));
        Some(candidates)
    }

    pub fn prepare_indexed_texture_demand(
        &self,
        project: &Project,
        candidates: &HashSet<&AssetId>,
    ) -> Result<IndexedTextureDemand> {
        let batch = self
            .authored_indexed
            .as_ref()
            .context("missing authored indexed batch")?;
        let indices = batch
            .mesh
            .wide_indices()
            .context("missing authored indexed draw indices")?;
        let mut read = batch
            .mesh
            .material_vertex_reader()
            .context("missing authored indexed material vertices")?;
        let anisotropy = project.scenes[self.scene].material_anisotropy();
        let mut draws = Vec::with_capacity(batch.ranges.len());
        let mut samples = Vec::new();
        for range in &batch.ranges {
            let SurfaceKind::Material(index) = range.kind else {
                draws.push(None);
                continue;
            };
            let surface = &batch.materials[index];
            let roles: Vec<_> = surface
                .definition
                .texture_roles()
                .into_iter()
                .enumerate()
                .filter_map(|(role, (_, id, _))| {
                    let id = id.filter(|id| candidates.contains(id))?;
                    let size = project.texture_dimensions(id)?;
                    Some((role, id, size, surface.mip_anisotropy(role, anisotropy)))
                })
                .collect();
            let draw = indices
                .get(range.start as usize..range.end as usize)
                .context("invalid authored material draw range")?;
            draws.push(DrawFootprint::build(draw, &mut read, &roles, &mut samples));
        }
        Ok(IndexedTextureDemand {
            mesh: Some(batch.mesh.clone()),
            draws,
        })
    }
}

impl SceneFrame<'_> {
    pub fn indexed_texture_demand(
        &self,
        extent: Extent,
        demand: &IndexedTextureDemand,
        mut observe: impl FnMut(&AssetId, f32),
    ) -> Result<()> {
        let visibility = self
            .visibility
            .context("texture mip demand requires indexed visibility")?;
        let mesh = visibility
            .mesh()
            .context("texture mip demand requires an indexed mesh")?;
        let instances = visibility
            .resident_instances()
            .context("texture mip demand requires resident instances")?;
        ensure!(
            demand
                .mesh
                .as_ref()
                .is_some_and(|source| source.same_allocation(mesh)),
            "texture mip demand was prepared for a different indexed mesh"
        );
        let draw_ends = mesh.draw_group_ends();
        let slot_ends = instances.group_ends();
        ensure!(
            draw_ends.len() == slot_ends.len()
                && demand.draws.len() == self.surface_ranges.len()
                && draw_ends.last().copied() == Some(demand.draws.len() as u32)
                && slot_ends.last().copied() == Some(visibility.instance_count() as u32),
            "texture mip demand requires authored indexed draw groups"
        );
        let clip = Mat4::from_cols_array_2d(visibility.view.clip_from_world());
        let values = visibility.instances();
        let (mut first_draw, mut first_slot) = (0, 0);
        for (&draw_end, &slot_end) in draw_ends.iter().zip(slot_ends) {
            let draws = &demand.draws[first_draw..draw_end as usize];
            if draws.iter().all(Option::is_none) {
                first_draw = draw_end as usize;
                first_slot = slot_end as usize;
                continue;
            }
            for (offset, value) in values[first_slot..slot_end as usize].iter().enumerate() {
                let slot = first_slot + offset;
                if !visibility.camera_contains(slot) {
                    continue;
                }
                let [x, y, z, half] = value.center_half_size;
                for draw in draws.iter().flatten() {
                    let center = Vec3::new(x, y, z) + draw.center * half;
                    let bounds = VisibilityInstance {
                        center_half_size: center.extend(draw.half * half).to_array(),
                        color: value.color,
                    };
                    if visibility.view.contains(&bounds) {
                        draw.observe(clip, center, half, extent, &mut observe);
                    }
                }
            }
            first_draw = draw_end as usize;
            first_slot = slot_end as usize;
        }
        Ok(())
    }
}
