use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use glam::Mat4;
use zeph_asset::AssetId;
use zeph_rhi::{
    Extent, MAX_MATERIAL_DECALS, MaterialDecalFrame, MaterialDecalProjector, MaterialDecalTiles,
    MaterialDecalUniform, TextureHandle,
};
use zeph_scene::{EntityId, Runtime};

use crate::{EntityScene, Project, picking::AuthoredGeometry};

use super::{Projector, atlas::AtlasPlan, tiles};

struct Placement {
    entity: EntityId,
    weights: [f32; 4],
    textures: [Option<usize>; 4],
}

pub(in crate::presenter) struct MaterialDecalScene {
    pub atlas: AtlasPlan,
    placements: Vec<Placement>,
    projectors: MaterialDecalUniform,
    tiles: MaterialDecalTiles,
    extent: Extent,
    pub skipped: usize,
}

impl MaterialDecalScene {
    pub(in crate::presenter) fn new(
        project: &Project,
        scene: &EntityScene,
        geometry: &AuthoredGeometry,
        hidden: &HashSet<&str>,
    ) -> Result<Option<Self>> {
        let mut decals = scene
            .entities
            .iter()
            .filter_map(|entity| {
                let decal = entity.components.projected_decal()?;
                if !decal.affect_material
                    || !decal.enabled
                    || decal.opacity == 0.0
                    || hidden.contains(entity.id.as_str())
                {
                    return None;
                }
                Some((entity, decal, decal.texture.as_ref()?))
            })
            .peekable();
        if decals.peek().is_none() {
            return Ok(None);
        }
        let entities: HashMap<_, _> = geometry.entities().map(|(id, name)| (name, id)).collect();
        let mut sources = Vec::new();
        let mut lookup = HashMap::<&AssetId, usize>::new();
        let mut source = |id: &AssetId| -> Result<usize> {
            if let Some(&index) = lookup.get(id) {
                return Ok(index);
            }
            let (id, texture) = project
                .textures
                .get_key_value(id)
                .with_context(|| format!("missing cooked projected material texture {id}"))?;
            let index = sources.len();
            sources.push((id.clone(), texture.clone()));
            lookup.insert(id, index);
            Ok(index)
        };
        let mut placements = Vec::new();
        let mut skipped = 0;
        for (entity, decal, color) in decals {
            let Some(&entity) = entities.get(entity.id.as_str()) else {
                continue;
            };
            if placements.len() == MAX_MATERIAL_DECALS {
                skipped += 1;
                continue;
            }
            placements.push(Placement {
                entity,
                weights: [
                    decal.opacity,
                    decal.albedo_mix,
                    decal.normal_strength,
                    decal.emission_energy,
                ],
                textures: [
                    Some(source(color)?),
                    decal.normal.as_ref().map(&mut source).transpose()?,
                    decal.orm.as_ref().map(&mut source).transpose()?,
                    decal.emission.as_ref().map(&mut source).transpose()?,
                ],
            });
        }
        if placements.is_empty() {
            return Ok(None);
        }
        let atlas = AtlasPlan::new(sources)?;
        let mut projectors = MaterialDecalUniform::default();
        projectors.rects[..atlas.rects.len()].copy_from_slice(&atlas.rects);
        Ok(Some(Self {
            atlas,
            placements,
            projectors,
            tiles: MaterialDecalTiles::default(),
            extent: Extent::default(),
            skipped,
        }))
    }

    pub fn update(&mut self, runtime: &Runtime, clip: Mat4, extent: Extent) {
        let mut local = [Mat4::IDENTITY; MAX_MATERIAL_DECALS];
        let mut count = 0;
        for placement in &self.placements {
            let Some(projector) = runtime
                .extracted_transform(placement.entity)
                .and_then(Projector::new)
            else {
                continue;
            };
            let [color, normal, orm, emission] = placement
                .textures
                .map(|index| index.map_or([0; 4], |index| self.atlas.maps[index]));
            local[count] = projector.local;
            self.projectors.projectors[count] = MaterialDecalProjector {
                local_from_world: projector.local.to_cols_array_2d(),
                direction: projector.direction.extend(0.0).to_array(),
                weights: placement.weights,
                color,
                normal,
                orm,
                emission,
            };
            count += 1;
        }
        let [shift, columns, rows] = if count == 0 {
            [0; 3]
        } else {
            tiles::bin(
                &mut self.tiles,
                extent,
                clip,
                local[..count].iter().copied(),
            )
        };
        self.projectors.count_and_grid = [count as u32, shift, columns, rows];
        self.extent = extent;
    }

    pub fn has_projectors(&self) -> bool {
        self.projectors.count_and_grid[0] != 0
    }

    pub fn projectors(&self) -> usize {
        self.placements.len()
    }

    pub fn frame(&self, [color_atlas, data_atlas]: [TextureHandle; 2]) -> MaterialDecalFrame<'_> {
        MaterialDecalFrame {
            color_atlas,
            data_atlas,
            projectors: &self.projectors,
            tiles: &self.tiles,
            grid_extent: self.extent,
        }
    }
}
