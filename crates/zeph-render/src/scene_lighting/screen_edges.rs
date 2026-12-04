use anyhow::Result;
use serde::{Deserialize, Serialize};
use zeph_rhi::ScreenEdgeUniform;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenEdgeSettings {
    pub enabled: bool,
    pub color: [f32; 3],
    pub opacity: f32,
    pub width: u8,
    pub depth_threshold: f32,
    pub crease_angle: f32,
}

impl Default for ScreenEdgeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            color: [0.018, 0.024, 0.050],
            opacity: 0.85,
            width: 2,
            depth_threshold: 0.03,
            crease_angle: 55.0,
        }
    }
}

impl ScreenEdgeSettings {
    pub(super) fn uniform(self) -> ScreenEdgeUniform {
        let [red, green, blue] = self.color;
        ScreenEdgeUniform {
            color_opacity: [red, green, blue, self.opacity],
            shape: [
                f32::from(self.width),
                self.depth_threshold,
                self.crease_angle,
                0.0,
            ],
        }
    }

    pub(crate) fn validate(self) -> Result<()> {
        self.uniform().validate()
    }

    pub(crate) fn same_authored_value(self, other: Self) -> bool {
        let value = self.uniform();
        let other_value = other.uniform();
        self.enabled == other.enabled
            && value.color_opacity.map(f32::to_bits) == other_value.color_opacity.map(f32::to_bits)
            && value.shape.map(f32::to_bits) == other_value.shape.map(f32::to_bits)
    }
}
