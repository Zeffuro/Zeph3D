use anyhow::Result;
use zeph_asset::AssetId;
use zeph_rhi::{MAX_TERRAIN_PAINT_AXIS, TerrainPaint, TerrainPaintUniforms};

use crate::SceneTextureCache;

use super::{MAX_SAMPLES, TerrainSettings};

const _: () = assert!(MAX_SAMPLES as usize == MAX_TERRAIN_PAINT_AXIS);

#[derive(PartialEq)]
pub(crate) struct TerrainSurface {
    uniforms: TerrainPaintUniforms,
    textures: [Option<AssetId>; 4],
    vertices: u32,
}

impl TerrainSurface {
    pub(super) fn new(terrain: &TerrainSettings) -> Option<Box<Self>> {
        terrain.texture_ids().next()?;
        let mut uniforms = TerrainPaintUniforms {
            origin_and_inverse_cell: [
                terrain.origin[0],
                terrain.origin[2],
                terrain.cell_size.recip(),
                0.0,
            ],
            size_and_layers: [u32::from(terrain.width), u32::from(terrain.depth), 0, 0],
            ..Default::default()
        };
        let mut textures = [None, None, None, None];
        for (index, layer) in terrain.layers.iter().enumerate() {
            let Some(texture) = &layer.base_color_texture else {
                continue;
            };
            textures[index] = Some(texture.clone());
            if layer.weights.iter().any(|&weight| weight > 0.0) {
                uniforms.size_and_layers[2] |= 1 << index;
            }
            uniforms.layer_colors[index][..3].copy_from_slice(&layer.color);
            uniforms.inverse_tile_sizes[index][..2]
                .copy_from_slice(&layer.tile_size.map(f32::recip));
        }
        for (sample, weights) in uniforms
            .weights
            .as_flattened_mut()
            .iter_mut()
            .take(terrain.heights.len())
            .enumerate()
        {
            let total = terrain
                .layers
                .iter()
                .map(|layer| layer.weights[sample])
                .sum::<f32>()
                .max(1.0);
            for (index, layer) in terrain.layers.iter().enumerate() {
                weights[index] = layer.weights[sample] / total;
            }
        }
        Some(Box::new(Self {
            uniforms,
            textures,
            vertices: terrain.vertex_budget() as u32,
        }))
    }

    pub(crate) fn texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.textures.iter().flatten()
    }

    pub(crate) fn is_painted(&self) -> bool {
        self.uniforms.size_and_layers[2] != 0
    }

    pub(crate) fn binding(&self, cache: &SceneTextureCache) -> Result<TerrainPaint<'_>> {
        let [a, b, c, d] = self.textures.each_ref().map(Option::as_ref);
        Ok(TerrainPaint {
            vertices: self.vertices,
            uniforms: &self.uniforms,
            textures: [
                cache.resolve(a)?,
                cache.resolve(b)?,
                cache.resolve(c)?,
                cache.resolve(d)?,
            ],
        })
    }
}
