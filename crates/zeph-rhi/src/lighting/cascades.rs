use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

use super::LightingFrame;

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct ShadowCascadeUniform {
    pub far_matrix: [[f32; 4]; 4],
    // Blend start and end, followed by fade start and maximum depth.
    pub depth: [f32; 4],
    // Normalized shadow depth per texel for the near and far tiles.
    pub bias: [f32; 4],
}

impl ShadowCascadeUniform {
    pub(super) fn validate(&self, near_matrix: &[[f32; 4]; 4]) -> Result<()> {
        let [start, end, fade, far] = self.depth;
        if self.depth == [0.0; 4] {
            return Ok(());
        }
        ensure!(
            start >= 0.2
                && end > start
                && fade >= end
                && far > fade
                && far <= 256.0
                && valid_projection(near_matrix)
                && valid_projection(&self.far_matrix)
                && self.bias[..2]
                    .iter()
                    .all(|value| (0.0..=1.0).contains(value))
                && self.bias[2..] == [0.0; 2],
            "invalid directional shadow cascade uniforms"
        );
        Ok(())
    }
}

fn valid_projection(matrix: &[[f32; 4]; 4]) -> bool {
    if matrix.map(|column| column[3]) != [0.0, 0.0, 0.0, 1.0]
        || !matrix.iter().flatten().all(|value| value.is_finite())
    {
        return false;
    }
    (0..3).all(|row| {
        let length2 = matrix[..3]
            .iter()
            .map(|column| column[row] * column[row])
            .sum::<f32>();
        length2 > 0.0 && length2.is_finite()
    })
}

impl LightingFrame<'_> {
    pub fn uses_cascaded_shadows(&self) -> bool {
        self.uniforms.shadow_cascades.depth[3] > 0.0
    }
}
