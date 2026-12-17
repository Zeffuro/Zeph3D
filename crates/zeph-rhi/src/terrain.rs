use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

use crate::{AlphaMode, Frame, TextureHandle};

pub const MAX_TERRAIN_PAINT_AXIS: usize = 25;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct TerrainPaintUniforms {
    pub origin_and_inverse_cell: [f32; 4],
    pub size_and_layers: [u32; 4],
    pub inverse_tile_sizes: [[f32; 4]; 4],
    pub layer_colors: [[f32; 4]; 4],
    pub weights: [[[f32; 4]; MAX_TERRAIN_PAINT_AXIS]; MAX_TERRAIN_PAINT_AXIS],
}

const _: () = assert!(size_of::<TerrainPaintUniforms>() == 10_160);

impl Default for TerrainPaintUniforms {
    fn default() -> Self {
        Self::zeroed()
    }
}

#[derive(Clone, Copy)]
pub struct TerrainPaint<'a> {
    pub vertices: u32,
    pub uniforms: &'a TerrainPaintUniforms,
    pub textures: [TextureHandle; 4],
}

impl TerrainPaint<'_> {
    pub(crate) fn validate(self, frame: &Frame<'_>) -> Result<()> {
        let [width, depth, layers, _] = self.uniforms.size_and_layers;
        let limit = 2..=MAX_TERRAIN_PAINT_AXIS as u32;
        ensure!(
            limit.contains(&width)
                && limit.contains(&depth)
                && (1..=15).contains(&layers)
                && self.vertices == (width - 1) * (depth - 1) * 6,
            "invalid terrain paint grid"
        );
        if let Some(lighting) = frame.lighting {
            ensure!(
                (self.vertices as usize) <= lighting.vertices.len(),
                "terrain paint requires flat lighting geometry"
            );
        } else {
            let first = frame.stream_draws().first();
            ensure!(
                first.is_some_and(|draw| draw.first_vertex == 0
                    && draw.vertex_count >= self.vertices
                    && draw.texture.is_none()
                    && draw.alpha == AlphaMode::Opaque
                    && !draw.is_screen_overlay()
                    && !draw.is_particle()),
                "terrain paint requires a flat opaque vertex prefix"
            );
        }
        Ok(())
    }
}

pub const STANDARD_TERRAIN_SHADER: &str = concat!(
    include_str!("../shaders/geometry/coverage.wgsl"),
    include_str!("../shaders/geometry/vertex_color.wgsl"),
    "\nconst TERRAIN_SET: u32 = 0u;\n",
    include_str!("../shaders/terrain/sampling.wgsl"),
    include_str!("../shaders/terrain/standard.wgsl"),
);

pub const STANDARD_TERRAIN_SAMPLING_SHADER: &str = concat!(
    "\nconst TERRAIN_SET: u32 = 0u;\n",
    include_str!("../shaders/terrain/sampling.wgsl"),
);

pub const HDR_TERRAIN_SHADER: &str = concat!(
    include_str!("../shaders/geometry/coverage.wgsl"),
    include_str!("../shaders/lighting/lighting.wgsl"),
    include_str!("../shaders/lighting/directional_shadow.wgsl"),
    include_str!("../shaders/lighting/local_shadow.wgsl"),
    include_str!("../shaders/lighting/material_decals.wgsl"),
    "\nconst TERRAIN_SET: u32 = 3u;\n",
    include_str!("../shaders/terrain/sampling.wgsl"),
    include_str!("../shaders/terrain/hdr.wgsl"),
);

pub const HDR_TERRAIN_SURFACE_SHADER: &str = concat!(
    "\nconst TERRAIN_SET: u32 = 3u;\n",
    include_str!("../shaders/terrain/sampling.wgsl"),
    include_str!("../shaders/terrain/hdr.wgsl"),
);
