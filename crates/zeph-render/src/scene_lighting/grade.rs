use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_rhi::GradeUniform;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct GradeSettings {
    pub enabled: bool,
    pub gain: [f32; 3],
    pub contrast: f32,
    pub saturation: f32,
}

impl Default for GradeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gain: [1.0; 3],
            contrast: 1.0,
            saturation: 1.0,
        }
    }
}

impl GradeSettings {
    pub(crate) fn validate(self) -> Result<()> {
        ensure!(
            self.gain
                .into_iter()
                .chain([self.contrast, self.saturation])
                .all(|value| (0.0..=2.0).contains(&value)),
            "grade gain, contrast, and saturation must be finite and in 0..=2"
        );
        Ok(())
    }

    pub(crate) fn same_authored_value(self, other: Self) -> bool {
        self.enabled == other.enabled
            && self.gain.map(f32::to_bits) == other.gain.map(f32::to_bits)
            && self.contrast.to_bits() == other.contrast.to_bits()
            && self.saturation.to_bits() == other.saturation.to_bits()
    }

    pub(super) fn uniform(self) -> GradeUniform {
        if !self.enabled || self == Self::default() {
            return GradeUniform::default();
        }
        let [red, green, blue] = self.gain;
        GradeUniform {
            gain: [red, green, blue, 1.0],
            contrast_saturation: [self.contrast, self.saturation, 0.0, 0.0],
        }
    }
}
