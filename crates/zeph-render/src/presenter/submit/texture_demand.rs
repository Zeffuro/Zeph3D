use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use zeph_asset::AssetId;
use zeph_rhi::{Extent, VisibilityBasis, VisibilityInstance, VisibilityMesh};

use crate::{Project, SceneRenderer, material_library::SurfaceMaterial};

use super::{SceneFrame, SurfaceKind, SurfaceRange};

mod footprint;
#[cfg(test)]
mod tests;
use footprint::DrawFootprint;

#[derive(Default)]
pub struct IndexedTextureDemand {
    textures: HashMap<AssetId, [u32; 2]>,
    mesh: Option<VisibilityMesh>,
    anisotropy: u16,
    draws: Vec<CachedDraw>,
}

#[derive(Default)]
struct CachedDraw {
    range: Option<SurfaceRange>,
    footprint: Option<DrawFootprint>,
    affine: HashMap<usize, (VisibilityBasis, Option<DrawFootprint>)>,
}

fn texture_roles<'a>(
    surface: &'a SurfaceMaterial,
    textures: &HashMap<AssetId, [u32; 2]>,
    anisotropy: u16,
) -> impl Iterator<Item = (usize, &'a AssetId, [u32; 2], u16)> {
    surface
        .definition
        .texture_roles()
        .into_iter()
        .enumerate()
        .filter_map(move |(role, (_, id, _))| {
            let id = id?;
            let &size = textures.get(id)?;
            Some((role, id, size, surface.mip_anisotropy(role, anisotropy)))
        })
}

impl IndexedTextureDemand {
    fn refresh(
        &mut self,
        mesh: &VisibilityMesh,
        ranges: &[SurfaceRange],
        materials: &[SurfaceMaterial],
        anisotropy: u16,
    ) -> Result<()> {
        let prior = self.mesh.as_ref().filter(|_| self.anisotropy == anisotropy);
        if prior.is_some_and(|prior| prior.same_allocation(mesh)) {
            return Ok(());
        }
        let indices = mesh
            .wide_indices()
            .context("missing authored indexed draw indices")?;
        let mut read = mesh
            .material_vertex_reader()
            .context("missing authored indexed material vertices")?;
        let old_indices = prior.and_then(VisibilityMesh::wide_indices);
        self.draws.resize_with(ranges.len(), CachedDraw::default);
        let mut samples = Vec::new();
        let mut roles = Vec::new();
        for (&range, cached) in ranges.iter().zip(&mut self.draws) {
            let SurfaceKind::Material(index) = range.kind else {
                *cached = CachedDraw::default();
                continue;
            };
            let surface = materials
                .get(index)
                .context("missing material for indexed texture demand")?;
            let span = range.start as usize..range.end as usize;
            let draw = indices
                .get(span.clone())
                .context("invalid authored material draw range")?;
            if cached.range == Some(range)
                && let Some(previous) = prior
                && let Some(footprint) = &cached.footprint
                && mesh.shares_material_vertex_span(previous, footprint.vertices.clone())
                && old_indices
                    .and_then(|indices| indices.get(span))
                    .is_some_and(|old| std::ptr::eq(draw, old) || draw == old)
            {
                continue;
            }
            roles.clear();
            roles.extend(texture_roles(surface, &self.textures, anisotropy));
            *cached = CachedDraw {
                range: Some(range),
                footprint: DrawFootprint::build(draw, &mut read, &roles, &mut samples, |p| p),
                affine: HashMap::new(),
            };
        }
        self.mesh = Some(mesh.clone());
        self.anisotropy = anisotropy;
        Ok(())
    }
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
            .chain(self.surfaces.sprite_texture_ids())
            .chain(self.entity_skins.prefab_texture_ids())
            .chain(
                lighting
                    .material_mesh
                    .materials
                    .iter()
                    .flat_map(|surface| surface.definition.texture_ids()),
            )
            .collect();
        let mut candidates = HashSet::new();
        for surface in batch.draw_data().1 {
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
        let mut demand = IndexedTextureDemand {
            textures: candidates
                .iter()
                .filter_map(|&id| Some((id.clone(), project.texture_dimensions(id)?)))
                .collect(),
            ..Default::default()
        };
        let (mesh, materials, ranges) = batch.draw_data();
        demand.refresh(
            mesh,
            ranges,
            materials,
            project.scenes[self.scene].material_anisotropy(),
        )?;
        Ok(demand)
    }
}

impl SceneFrame<'_> {
    pub fn indexed_texture_demand(
        &self,
        extent: Extent,
        demand: &mut IndexedTextureDemand,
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
        demand.refresh(
            mesh,
            self.surface_ranges,
            self.materials,
            self.material_anisotropy,
        )?;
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
        let mut read = mesh
            .material_vertex_reader()
            .context("missing authored indexed material vertices")?;
        let indices = mesh
            .wide_indices()
            .context("missing authored indexed draw indices")?;
        let mut roles = Vec::new();
        let mut samples = Vec::new();
        let (mut first_draw, mut first_slot) = (0, 0);
        for (&draw_end, &slot_end) in draw_ends.iter().zip(slot_ends) {
            let draws = &mut demand.draws[first_draw..draw_end as usize];
            if draws.iter().all(|draw| draw.footprint.is_none()) {
                first_draw = draw_end as usize;
                first_slot = slot_end as usize;
                continue;
            }
            for draw in draws.iter_mut() {
                draw.affine
                    .retain(|&slot, (basis, _)| instances.basis(slot) == Some(basis));
            }
            for slot in first_slot..slot_end as usize {
                if !visibility.camera_contains(slot) {
                    continue;
                }
                let value = visibility.instance(slot);
                let [x, y, z, half] = value.center_half_size;
                let basis = instances.basis(slot);
                for cached in draws.iter_mut() {
                    let Some(rest) = &cached.footprint else {
                        continue;
                    };
                    let (draw, half) = if let Some(basis) = basis {
                        let range = cached.range.context("missing indexed material range")?;
                        let SurfaceKind::Material(material) = range.kind else {
                            unreachable!("a texture footprint belongs to a material draw");
                        };
                        let (_, footprint) = cached.affine.entry(slot).or_insert_with(|| {
                            roles.clear();
                            roles.extend(texture_roles(
                                &self.materials[material],
                                &demand.textures,
                                self.material_anisotropy,
                            ));
                            let draw = &indices[range.start as usize..range.end as usize];
                            let footprint =
                                DrawFootprint::build(draw, &mut read, &roles, &mut samples, |p| {
                                    basis.offset(p)
                                });
                            (*basis, footprint)
                        });
                        let Some(footprint) = footprint.as_ref() else {
                            continue;
                        };
                        (footprint, 1.0)
                    } else {
                        (rest, half)
                    };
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
