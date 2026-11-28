use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillDirection {
    #[default]
    LeftToRight,
    RightToLeft,
    BottomToTop,
    TopToBottom,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProgressBar {
    pub min: f64,
    pub max: f64,
    pub value: f64,
    pub direction: FillDirection,
    pub fill: [f32; 3],
    pub track: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variable: Option<String>,
}

impl Default for ProgressBar {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: 100.0,
            value: 75.0,
            direction: FillDirection::LeftToRight,
            fill: [0.09, 0.62, 0.31],
            track: [0.035, 0.06, 0.08],
            variable: None,
        }
    }
}

impl ProgressBar {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.min.is_finite()
                && self.max.is_finite()
                && self.min < self.max
                && self.value.is_finite(),
            "progress bar requires a finite value and a strictly increasing range"
        );
        ensure!(
            self.fill
                .into_iter()
                .chain(self.track)
                .all(|channel| (0.0..=1.0).contains(&channel)),
            "progress bar colors must be in the range from 0 to 1"
        );
        ensure!(
            self.variable.as_ref().is_none_or(|name| !name.is_empty()),
            "invalid progress bar variable name"
        );
        Ok(())
    }

    pub fn fraction(&self, value: f64) -> f32 {
        if value <= self.min {
            0.0
        } else if value >= self.max {
            1.0
        } else {
            let span = self.max - self.min;
            if span.is_finite() {
                ((value - self.min) / span) as f32
            } else {
                ((value * 0.5 - self.min * 0.5) / (self.max * 0.5 - self.min * 0.5)) as f32
            }
        }
    }
}
