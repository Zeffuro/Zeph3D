use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

use super::LocalLightUniform;

pub const LOCAL_SHADOW_TILE_SIZE: u32 = 512;
pub const LOCAL_SHADOW_ATLAS_COLUMNS: u32 = 4;
pub const LOCAL_SHADOW_ATLAS_ROWS: u32 = 2;
pub const MAX_LOCAL_SHADOW_FACES: usize =
    (LOCAL_SHADOW_ATLAS_COLUMNS * LOCAL_SHADOW_ATLAS_ROWS) as usize;

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct LocalShadowUniform {
    pub matrices: [[[f32; 4]; 4]; MAX_LOCAL_SHADOW_FACES],
    pub counts: [u32; 4],
}

impl LocalShadowUniform {
    pub(super) fn validate(&self, lights: &[LocalLightUniform]) -> Result<()> {
        let [count, pad0, pad1, pad2] = self.counts;
        let count = count as usize;
        ensure!(
            count <= MAX_LOCAL_SHADOW_FACES && [pad0, pad1, pad2] == [0; 3],
            "local shadow atlas face count is invalid"
        );
        let mut used = 0;
        for light in lights {
            let first = light.cone[2];
            if first != 0.0 {
                ensure!(
                    first == (used + 1) as f32,
                    "invalid local shadow face offset"
                );
                used += if light.cone[1] == 1.0 { 1 } else { 6 };
            }
        }
        ensure!(
            used == count
                && self.matrices[..count]
                    .iter()
                    .flatten()
                    .flatten()
                    .all(|v| v.is_finite()),
            "invalid local shadow face data"
        );
        Ok(())
    }
}
