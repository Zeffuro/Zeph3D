use harfrust::{Feature, Tag};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    Start,
    Center,
    End,
}

impl Alignment {
    pub fn offset(self, remaining: f32, rtl: bool) -> f32 {
        let remaining = remaining.max(0.0);
        match self {
            Self::Start if rtl => remaining,
            Self::Center => remaining * 0.5,
            Self::End if !rtl => remaining,
            _ => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub kerning: bool,
    pub letter_spacing: f32,
    pub line_spacing: f32,
    pub alignment: Alignment,
}

impl Default for Format {
    fn default() -> Self {
        Self {
            kerning: true,
            letter_spacing: 0.0,
            line_spacing: 0.0,
            alignment: Alignment::Start,
        }
    }
}

impl Format {
    pub(super) fn with_features<T>(self, shape: impl FnOnce(&[Feature]) -> T) -> T {
        if self.kerning {
            shape(&[])
        } else {
            shape(&[Feature::new(Tag::new(b"kern"), 0, ..)])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GlyphSource, Typeface, layout_formatted};

    fn formatted(text: &str, width: f32, wrap: bool, format: Format) -> Vec<crate::Glyph> {
        layout_formatted(text, [width, 12.0], wrap, None, format)
    }

    #[test]
    fn kerning_toggle_changes_pair_spacing_without_changing_glyphs() {
        let defaults = Format::default();
        let unkerned = formatted(
            "AV",
            8.0,
            false,
            Format {
                kerning: false,
                ..defaults
            },
        );
        let kerned = formatted("AV", 8.0, false, defaults);
        assert_eq!(unkerned[0].texels, kerned[0].texels);
        assert_eq!(unkerned[1].texels, kerned[1].texels);
        assert!(unkerned[1].min[0] - kerned[1].min[0] > 0.01);
    }

    #[test]
    fn tracking_preserves_combining_clusters_and_crosses_font_boundaries()
    -> Result<(), crate::TypefaceError> {
        let font = Typeface::from_bytes(crate::FONT_DATA[0].to_vec())?;
        let defaults = Format::default();
        let text = "e\u{301}🐱X";
        let plain = layout_formatted(text, [8.0, 3.0], false, Some(&font), defaults);
        let tracked = layout_formatted(
            text,
            [8.0, 3.0],
            false,
            Some(&font),
            Format {
                letter_spacing: 0.25,
                ..defaults
            },
        );
        assert_eq!(plain.len(), 3);
        assert_eq!(tracked[0], plain[0]);
        assert_eq!(tracked[1].source, GlyphSource::Bundled);
        assert_eq!(tracked[2].source, GlyphSource::Project);
        for (i, (plain, tracked)) in plain.iter().zip(&tracked).enumerate() {
            assert_eq!(plain.texels, tracked.texels);
            assert!((tracked.min[0] - plain.min[0] - i as f32 * 0.25).abs() < 1e-6);
        }
        Ok(())
    }

    #[test]
    fn tracking_participates_in_wrap_and_leading_controls_line_positions() {
        let defaults = Format::default();
        let flat = formatted("A A", 2.4, true, defaults);
        let tracked = formatted(
            "A A",
            2.4,
            true,
            Format {
                letter_spacing: 0.75,
                line_spacing: 0.5,
                ..defaults
            },
        );
        assert_eq!(flat[0].min[1], flat[1].min[1]);
        assert!((tracked[1].min[1] - tracked[0].min[1] - crate::LINE_HEIGHT - 0.5).abs() < 1e-6);
    }

    #[test]
    fn alignments_follow_paragraph_direction() {
        let left = |text, alignment| {
            formatted(
                text,
                8.0,
                false,
                Format {
                    alignment,
                    ..Format::default()
                },
            )[0]
            .min[0]
        };
        let [start, center, end] = [Alignment::Start, Alignment::Center, Alignment::End];
        assert!(left("AB", start) < left("AB", center));
        assert!(left("AB", center) < left("AB", end));
        assert!(left("אב", start) > left("אב", center));
        assert!(left("אב", center) > left("אב", end));
    }
}
