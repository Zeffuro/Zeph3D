use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

use crate::{Extent, TextureHandle};

pub const MAX_MATERIAL_DECALS: usize = 12;
pub const MAX_DECAL_MIP_RECTS: usize = MAX_MATERIAL_DECALS * 4 * 13;
pub const MAX_DECAL_TILES: usize = 8192;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct MaterialDecalProjector {
    pub local_from_world: [[f32; 4]; 4],
    pub direction: [f32; 4],
    pub weights: [f32; 4],
    pub color: [u32; 4],
    pub normal: [u32; 4],
    pub orm: [u32; 4],
    pub emission: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct MaterialDecalUniform {
    /// Projector count, tile shift, column count, row count. A zero grid uses all projectors.
    pub count_and_grid: [u32; 4],
    pub projectors: [MaterialDecalProjector; MAX_MATERIAL_DECALS],
    pub rects: [[u32; 4]; MAX_DECAL_MIP_RECTS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct MaterialDecalTiles {
    pub masks: [[u32; 4]; MAX_DECAL_TILES / 8],
}

impl Default for MaterialDecalUniform {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl Default for MaterialDecalTiles {
    fn default() -> Self {
        Self::zeroed()
    }
}

#[derive(Clone, Copy)]
pub struct MaterialDecalFrame<'a> {
    pub color_atlas: TextureHandle,
    pub data_atlas: TextureHandle,
    pub projectors: &'a MaterialDecalUniform,
    pub tiles: &'a MaterialDecalTiles,
    pub grid_extent: Extent,
}

impl MaterialDecalFrame<'_> {
    pub(crate) fn validate(&self) -> Result<()> {
        let [count, shift, columns, rows] = self.projectors.count_and_grid;
        ensure!(
            count as usize <= MAX_MATERIAL_DECALS
                && (columns == 0 && rows == 0
                    || columns != 0
                        && rows != 0
                        && shift < 32
                        && self.grid_extent.width.div_ceil(1 << shift) == columns
                        && self.grid_extent.height.div_ceil(1 << shift) == rows
                        && u64::from(columns) * u64::from(rows) <= MAX_DECAL_TILES as u64),
            "invalid material decal projector count or grid"
        );
        for projector in &self.projectors.projectors[..count as usize] {
            ensure!(
                projector
                    .local_from_world
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite())
                    && projector.direction.iter().all(|v| v.is_finite())
                    && projector.weights.iter().all(|v| v.is_finite())
                    && projector.color[1] != 0,
                "invalid material decal projector"
            );
            for [first, count, width, height] in [
                projector.color,
                projector.normal,
                projector.orm,
                projector.emission,
            ] {
                ensure!(
                    count == 0
                        || count <= 13
                            && width > 0
                            && height > 0
                            && u64::from(first) + u64::from(count) <= MAX_DECAL_MIP_RECTS as u64,
                    "invalid material decal mip range"
                );
            }
        }
        Ok(())
    }
}

const _: () = {
    assert!(std::mem::size_of::<MaterialDecalProjector>() == 160);
    assert!(std::mem::size_of::<MaterialDecalUniform>() == 11_920);
    assert!(std::mem::size_of::<MaterialDecalTiles>() == 16_384);
};
