use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlignment {
    #[default]
    Start,
    Center,
    End,
}

impl TextAlignment {
    pub fn layout(self) -> zeph_text::Alignment {
        match self {
            Self::Start => zeph_text::Alignment::Start,
            Self::Center => zeph_text::Alignment::Center,
            Self::End => zeph_text::Alignment::End,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextFormat {
    pub kerning: bool,
    pub letter_spacing: f32,
    pub line_spacing: f32,
    pub alignment: TextAlignment,
}

impl Default for TextFormat {
    fn default() -> Self {
        Self {
            kerning: true,
            letter_spacing: 0.0,
            line_spacing: 0.0,
            alignment: TextAlignment::Start,
        }
    }
}

impl TextFormat {
    pub const SPACING_RANGE: std::ops::RangeInclusive<f32> = -32.0..=128.0;

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn validate(self) -> Result<()> {
        ensure!(
            Self::SPACING_RANGE.contains(&self.letter_spacing),
            "letter spacing must be between −32 and 128 UI pixels"
        );
        ensure!(
            Self::SPACING_RANGE.contains(&self.line_spacing),
            "line spacing must be between −32 and 128 UI pixels"
        );
        Ok(())
    }

    pub fn in_ems(self, font_size: f32) -> zeph_text::Format {
        zeph_text::Format {
            kerning: self.kerning,
            letter_spacing: self.letter_spacing / font_size,
            line_spacing: self.line_spacing / font_size,
            alignment: self.alignment.layout(),
        }
    }

    /// Horizontal advance and total width of a single line of bitmap cells.
    pub fn bitmap_metrics(self, cells: usize, glyph_size: f32, scale: f32) -> (f32, f32) {
        let advance = (glyph_size + self.letter_spacing * scale).max(0.0);
        let width = if cells == 0 {
            0.0
        } else {
            (cells - 1) as f32 * advance + glyph_size
        };
        (advance, width)
    }
}
