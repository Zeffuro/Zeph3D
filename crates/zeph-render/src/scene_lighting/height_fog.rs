use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_rhi::HeightFogUniform;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeightFogSettings {
    pub enabled: bool,
    pub color: [f32; 3],
    pub base_height: f32,
    pub half_height: f32,
    pub density: f32,
}

impl Default for HeightFogSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            color: [0.20, 0.28, 0.38],
            base_height: -1.05,
            half_height: 0.8,
            density: 0.15,
        }
    }
}

impl HeightFogSettings {
    pub(crate) fn validate(self) -> Result<()> {
        ensure!(
            self.color
                .into_iter()
                .all(|value| (0.0..=1.0).contains(&value)),
            "height fog color must be in 0..=1"
        );
        ensure!(
            (-10000.0..=10000.0).contains(&self.base_height)
                && (0.05..=10000.0).contains(&self.half_height),
            "height fog base must be in -10000..=10000 and half-height in 0.05..=10000"
        );
        ensure!(
            (0.0..=4.0).contains(&self.density),
            "height fog density must be in 0..=4"
        );
        Ok(())
    }

    pub(crate) fn same_authored_value(self, other: Self) -> bool {
        self.enabled == other.enabled
            && self.color.map(f32::to_bits) == other.color.map(f32::to_bits)
            && self.base_height.to_bits() == other.base_height.to_bits()
            && self.half_height.to_bits() == other.half_height.to_bits()
            && self.density.to_bits() == other.density.to_bits()
    }

    pub(super) fn uniform(self) -> HeightFogUniform {
        let [red, green, blue] = self.color;
        HeightFogUniform {
            color_density: [red, green, blue, self.density],
            profile: [self.base_height, self.half_height, 0.0, 0.0],
        }
    }
}
