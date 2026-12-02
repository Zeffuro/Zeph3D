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
    #[serde(skip_serializing_if = "ColorBalance::is_neutral")]
    pub balance: ColorBalance,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColorBalance {
    pub warmth: f32,
    pub tint: f32,
    pub shadows: [f32; 3],
    pub midtones: [f32; 3],
    pub highlights: [f32; 3],
    pub black_point: f32,
    pub white_point: f32,
}

impl ColorBalance {
    pub const MIN_LEVEL_RANGE: f32 = 0.001;
    pub const NEUTRAL: Self = Self {
        warmth: 0.0,
        tint: 0.0,
        shadows: [1.0; 3],
        midtones: [1.0; 3],
        highlights: [1.0; 3],
        black_point: 0.0,
        white_point: 1.0,
    };

    fn is_neutral(&self) -> bool {
        *self == Self::NEUTRAL
    }

    fn validate(self) -> Result<()> {
        ensure!(
            [self.warmth, self.tint]
                .into_iter()
                .all(|n| (-1.0..=1.0).contains(&n)),
            "grade warmth and tint must be in -1..=1"
        );
        ensure!(
            [self.shadows, self.midtones, self.highlights]
                .into_iter()
                .flatten()
                .all(|n| (0.0..=1.0).contains(&n)),
            "tonal range colors must be in 0..=1"
        );
        ensure!(
            self.black_point >= 0.0
                && self.white_point <= 1.0
                && self.white_point >= self.black_point + Self::MIN_LEVEL_RANGE,
            "grade white point must exceed black point by at least 0.001 within 0..=1"
        );
        Ok(())
    }

    pub(crate) fn ranges(self) -> [[f32; 4]; 3] {
        if self.is_neutral() {
            return [[0.0; 4]; 3];
        }
        let packed = |color: [f32; 3], parameter| {
            [color[0] - 1.0, color[1] - 1.0, color[2] - 1.0, parameter]
        };
        [
            packed(self.shadows, self.black_point),
            packed(self.midtones, 1.0 - self.white_point),
            packed(self.highlights, 1.0),
        ]
    }
}

impl Default for ColorBalance {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

impl Default for GradeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gain: [1.0; 3],
            contrast: 1.0,
            saturation: 1.0,
            balance: ColorBalance::NEUTRAL,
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
        self.balance.validate()
    }

    pub(crate) fn same_authored_value(self, other: Self) -> bool {
        self.enabled == other.enabled
            && self.gain.map(f32::to_bits) == other.gain.map(f32::to_bits)
            && self.contrast.to_bits() == other.contrast.to_bits()
            && self.saturation.to_bits() == other.saturation.to_bits()
            && self.balance == other.balance
    }

    pub(super) fn uniform(self) -> GradeUniform {
        if !self.enabled || self == Self::default() {
            return GradeUniform::default();
        }
        let [red, green, blue] = self.gain;
        GradeUniform {
            gain: [red, green, blue, 1.0],
            contrast_saturation: [
                self.contrast,
                self.saturation,
                self.balance.warmth,
                self.balance.tint,
            ],
        }
    }
}
