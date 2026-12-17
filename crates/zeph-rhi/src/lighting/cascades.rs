use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

use super::{LightingFrame, SHADOW_SIZE};

// Fitting, caster culling and both backends must agree for the lifetime of the atlas.
pub fn cascade_tile_size() -> u32 {
    static SIDE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *SIDE.get_or_init(|| tile_size(std::env::var("ZEPH_CASCADE_SIZE").ok().as_deref()))
}

fn tile_size(requested: Option<&str>) -> u32 {
    match requested {
        Some("2048") => 2048,
        _ => SHADOW_SIZE,
    }
}

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct ShadowCascadeUniform {
    pub far_matrix: [[f32; 4]; 4],
    // Blend start and end, followed by fade start and maximum depth.
    pub depth: [f32; 4],
    // Near and far depth per texel, filter (box, tent, bilinear), reserved.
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
                && matches!(self.bias[2], 0.0 | 1.0 | 2.0)
                && self.bias[3] == 0.0,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascade_resolution_rejects_unbounded_or_unknown_sizes() {
        for request in [None, Some("1024"), Some("4096"), Some("0"), Some("auto")] {
            assert_eq!(tile_size(request), 1024);
        }
        assert_eq!(tile_size(Some("2048")), 2048);
    }

    #[test]
    fn only_known_filters_are_valid_for_active_cascades() {
        let mut matrix = [[0.0; 4]; 4];
        for (i, column) in matrix.iter_mut().enumerate() {
            column[i] = 1.0;
        }
        let mut data = ShadowCascadeUniform {
            far_matrix: matrix,
            depth: [5.0, 7.0, 18.0, 20.0],
            ..Default::default()
        };
        for code in [0.0, 1.0, 2.0, -1.0, 0.5, 3.0, f32::NAN] {
            data.bias[2] = code;
            assert_eq!(
                data.validate(&matrix).is_ok(),
                [0.0, 1.0, 2.0].contains(&code)
            );
        }
        data.bias[2..].copy_from_slice(&[1.0, 1.0]);
        assert!(data.validate(&matrix).is_err());
    }
}
