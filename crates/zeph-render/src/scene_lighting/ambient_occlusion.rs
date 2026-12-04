use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AmbientOcclusionSettings {
    pub enabled: bool,
    pub radius: f32,
    pub intensity: f32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub multi_bounce: bool,
}

impl Default for AmbientOcclusionSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            radius: 1.2,
            intensity: 1.5,
            multi_bounce: false,
        }
    }
}

impl AmbientOcclusionSettings {
    pub(crate) fn validate(self) -> Result<()> {
        ensure!(
            (0.1..=4.0).contains(&self.radius) && (0.0..=4.0).contains(&self.intensity),
            "ambient occlusion radius must be in 0.1..=4 and intensity must be in 0..=4"
        );
        Ok(())
    }

    pub(crate) fn same_authored_value(self, other: Self) -> bool {
        self.enabled == other.enabled
            && self.radius.to_bits() == other.radius.to_bits()
            && self.intensity.to_bits() == other.intensity.to_bits()
            && self.multi_bounce == other.multi_bounce
    }
}
