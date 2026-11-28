use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextEffects {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<TextOutline>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<TextShadow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextOutline {
    pub width: f32,
    pub color: [f32; 4],
}

impl TextOutline {
    pub const WIDTH_RANGE: std::ops::RangeInclusive<f32> = 0.5..=4.0;
}

impl Default for TextOutline {
    fn default() -> Self {
        Self {
            width: 1.0,
            color: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextShadow {
    pub offset: [f32; 2],
    pub color: [f32; 4],
}

impl TextShadow {
    pub const OFFSET_RANGE: std::ops::RangeInclusive<f32> = -16.0..=16.0;
}

impl Default for TextShadow {
    fn default() -> Self {
        Self {
            offset: [2.0, 2.0],
            color: [0.0, 0.0, 0.0, 0.75],
        }
    }
}

impl TextEffects {
    pub fn is_empty(&self) -> bool {
        self.outline.is_none() && self.shadow.is_none()
    }

    pub fn draw_layers(self) -> usize {
        1 + usize::from(self.outline.is_some_and(|outline| outline.color[3] > 0.0))
            + usize::from(self.shadow.is_some_and(|shadow| shadow.color[3] > 0.0))
    }

    pub(crate) fn validate(self) -> Result<()> {
        if let Some(outline) = self.outline {
            ensure!(
                TextOutline::WIDTH_RANGE.contains(&outline.width),
                "text outline width must be between 0.5 and 4 UI pixels"
            );
            validate_color(outline.color)?;
        }
        if let Some(shadow) = self.shadow {
            ensure!(
                shadow
                    .offset
                    .iter()
                    .all(|value| TextShadow::OFFSET_RANGE.contains(value)),
                "text shadow offset must be between -16 and 16 UI pixels"
            );
            validate_color(shadow.color)?;
        }
        Ok(())
    }
}

fn validate_color(color: [f32; 4]) -> Result<()> {
    ensure!(
        color.iter().all(|value| (0.0..=1.0).contains(value)),
        "text effect color must be valid linear RGBA"
    );
    Ok(())
}
