use std::sync::OnceLock;

use ab_glyph::{Font, FontRef as OutlineFont, GlyphId, OutlinedGlyph, PxScale};
use harfrust::{Direction, FontRef, ShaperData, UnicodeBuffer};
use unicode_segmentation::UnicodeSegmentation;

pub const ATLAS_SIZE: [u32; 2] = [2048, 2688];
const CELL: u32 = 48;
const FIRST_ROW: u32 = 2;
const RASTER_EM: f32 = 24.0;
const LINE_HEIGHT: f32 = 1.24;
pub const FONT_NOTICES: &str = concat!(
    "Ubuntu Light — Copyright 2011 Canonical Ltd. Licensed under the Ubuntu Font Licence 1.0.\n\n",
    include_str!("../fonts/UFL.txt"),
    "\n\nNoto Emoji Regular — Copyright 2013 Google Inc. All Rights Reserved.\n\n",
    include_str!("../fonts/OFL.txt"),
);

const FONT_DATA: [&[u8]; 2] = [
    include_bytes!("../fonts/Ubuntu-Light.ttf"),
    include_bytes!("../fonts/NotoEmoji-Regular.ttf"),
];

struct Face {
    outline: OutlineFont<'static>,
    source: FontRef<'static>,
    shaping: ShaperData,
    first_cell: u32,
    units: f32,
}

fn fonts() -> &'static [Face; 2] {
    static FONTS: OnceLock<[Face; 2]> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut first_cell = (ATLAS_SIZE[0] / CELL) * FIRST_ROW;
        FONT_DATA.map(|data| {
            let outline = OutlineFont::try_from_slice(data).expect("bundled font outlines");
            let source = FontRef::new(data).expect("bundled font tables");
            let shaping = ShaperData::new(&source);
            let units = outline.units_per_em().expect("bundled font em size");
            let cell = first_cell;
            first_cell += outline.glyph_count() as u32;
            assert!(first_cell <= (ATLAS_SIZE[0] / CELL) * (ATLAS_SIZE[1] / CELL));
            Face {
                outline,
                source,
                shaping,
                first_cell: cell,
                units,
            }
        })
    })
}

impl Face {
    fn cell(&self, glyph: u16) -> [u32; 2] {
        let index = self.first_cell + u32::from(glyph);
        let columns = ATLAS_SIZE[0] / CELL;
        [index % columns * CELL, index / columns * CELL]
    }

    fn outline(&self, glyph: u16) -> Option<(OutlinedGlyph, f32)> {
        let outline = |em| {
            let scale = PxScale::from(em * self.outline.height_unscaled() / self.units);
            self.outline.outline_glyph(GlyphId(glyph).with_scale(scale))
        };
        let full = outline(RASTER_EM)?;
        let bounds = full.px_bounds();
        let side = bounds.width().max(bounds.height());
        if side > (CELL - 2) as f32 {
            let em = RASTER_EM * (CELL - 4) as f32 / side;
            Some((outline(em)?, em))
        } else {
            Some((full, RASTER_EM))
        }
    }
}

/// Visits the baked atlas texels. The bitmap UI occupies the upper-left 128×64 pixels.
pub fn rasterize(mut write: impl FnMut(u32, u32, u8)) -> Result<(), u16> {
    for face in fonts() {
        for id in 0..face.outline.glyph_count() as u16 {
            let Some((outline, _)) = face.outline(id) else {
                continue;
            };
            let bounds = outline.px_bounds();
            if bounds.width() > (CELL - 2) as f32 || bounds.height() > (CELL - 2) as f32 {
                return Err(id);
            }
            let [x, y] = face.cell(id);
            outline.draw(|gx, gy, coverage| {
                write(x + 1 + gx, y + 1 + gy, (coverage * 255.0).round() as u8);
            });
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub texels: [[f32; 2]; 2],
}

#[derive(Default)]
struct Line {
    glyphs: Vec<Glyph>,
    advance: f32,
    rtl: bool,
    clusters: Vec<(usize, f32)>,
}

fn supports(face: &Face, cluster: &str, direction: Direction) -> bool {
    let covers = cluster.chars().all(|ch| {
        matches!(ch, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
            || face.outline.glyph_id(ch).0 != 0
    });
    if covers || cluster.chars().count() == 1 {
        return covers;
    }
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(cluster);
    buffer.set_direction(direction);
    buffer.guess_segment_properties();
    let shaper = face.shaping.shaper(&face.source).build();
    shaper
        .shape(buffer, &[])
        .glyph_infos()
        .iter()
        .all(|glyph| glyph.glyph_id != 0)
}

fn shape(text: &str, direction: Direction, place: bool, track: bool) -> Line {
    let faces = fonts();
    let mut runs: Vec<(usize, Vec<(usize, &str)>)> = Vec::new();
    for (byte, cluster) in text.grapheme_indices(true) {
        let (font, cluster) = faces
            .iter()
            .position(|face| supports(face, cluster, direction))
            .map_or((0, "\u{fffd}"), |font| (font, cluster));
        match runs.last_mut() {
            Some((prior, span)) if *prior == font => span.push((byte, cluster)),
            _ => runs.push((font, vec![(byte, cluster)])),
        }
    }
    let rtl = direction == Direction::RightToLeft;
    if rtl {
        runs.reverse();
    }
    let mut line = Line {
        rtl,
        ..Line::default()
    };
    let mut buffer = UnicodeBuffer::new();
    for (font, span) in runs {
        let face = &faces[font];
        let shaper = face.shaping.shaper(&face.source).build();
        for (byte, cluster) in span {
            for ch in cluster.chars() {
                buffer.add(ch, byte as u32);
            }
        }
        buffer.set_direction(direction);
        buffer.guess_segment_properties();
        let output = shaper.shape(buffer, &[]);
        for (info, pos) in output.glyph_infos().iter().zip(output.glyph_positions()) {
            let cluster = info.cluster as usize;
            if track
                && line
                    .clusters
                    .last()
                    .is_none_or(|(previous, _)| *previous != cluster)
            {
                line.clusters.push((cluster, line.advance));
            }
            let id = info.glyph_id as u16;
            if place && let Some((outline, em)) = face.outline(id) {
                let bounds = outline.px_bounds();
                let [x, y] = face.cell(id).map(|p| p as f32);
                let origin = [
                    line.advance + pos.x_offset as f32 / face.units,
                    1.0 - pos.y_offset as f32 / face.units,
                ];
                let point = |p: ab_glyph::Point| [origin[0] + p.x / em, origin[1] + p.y / em];
                line.glyphs.push(Glyph {
                    min: point(bounds.min),
                    max: point(bounds.max),
                    texels: [
                        [x + 1.0, y + 1.0],
                        [x + 1.0 + bounds.width(), y + 1.0 + bounds.height()],
                    ],
                });
            }
            line.advance += pos.x_advance as f32 / face.units;
        }
        buffer = output.clear();
    }
    line
}

fn direction(text: &str) -> Direction {
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    buffer.direction()
}

fn fit(text: &str, width: f32, direction: Direction, wrap: bool) -> (usize, Line) {
    if !wrap || shape(text, direction, false, false).advance <= width {
        return (text.len(), shape(text, direction, true, false));
    }
    let fits =
        |end: &usize| shape(text[..*end].trim_end(), direction, false, false).advance <= width;
    let words: Vec<_> = text
        .split_word_bound_indices()
        .filter(|(byte, part)| *byte > 0 && part.starts_with(char::is_whitespace))
        .map(|(byte, _)| byte)
        .collect();
    let count = words.partition_point(fits);
    let end = if count > 0 {
        words[count - 1]
    } else {
        let clusters: Vec<_> = text
            .grapheme_indices(true)
            .map(|(byte, s)| byte + s.len())
            .collect();
        clusters[clusters.partition_point(fits).saturating_sub(1)]
    };
    (end, shape(text[..end].trim_end(), direction, true, false))
}

#[derive(Default)]
pub struct EditLine {
    pub glyphs: Vec<Glyph>,
    pub stops: Vec<(usize, f32)>,
}

/// Single-direction layout with caret positions in ems at UTF-8 grapheme starts and line end.
pub fn edit_line(text: &str) -> EditLine {
    let mut line = shape(text, Direction::LeftToRight, true, true);
    if line.clusters.first().is_none_or(|(byte, _)| *byte != 0) {
        line.clusters.insert(0, (0, 0.0));
    }
    line.clusters.push((text.len(), line.advance));
    let mut stops = Vec::new();
    for range in line.clusters.windows(2) {
        let [(first, left), (last, right)] = [range[0], range[1]];
        let cluster = &text[first..last];
        let count = cluster.graphemes(true).count() as f32;
        stops.extend(
            cluster
                .grapheme_indices(true)
                .enumerate()
                .map(|(index, (byte, _))| {
                    (first + byte, left + (right - left) * index as f32 / count)
                }),
        );
    }
    stops.push((text.len(), line.advance));
    EditLine {
        glyphs: line.glyphs,
        stops,
    }
}

/// Coordinates are relative to the label top-left, in ems.
pub fn layout(text: &str, width: f32, height: f32, wrap: bool) -> Vec<Glyph> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let mut glyphs = Vec::new();
    let mut top = 0.0;
    for paragraph in text.split('\n') {
        let direction = direction(paragraph);
        let mut remaining = paragraph;
        loop {
            if top >= height {
                return glyphs;
            }
            let (end, line) = fit(remaining, width, direction, wrap);
            let left = if line.rtl {
                (width - line.advance).max(0.0)
            } else {
                0.0
            };
            glyphs.extend(line.glyphs.into_iter().map(|mut glyph| {
                for point in [&mut glyph.min, &mut glyph.max] {
                    point[0] += left;
                    point[1] += top;
                }
                glyph
            }));
            top += LINE_HEIGHT;
            remaining = remaining[end..].trim_start();
            if remaining.is_empty() {
                break;
            }
        }
    }
    glyphs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaped_edit_stops_span_ligatures_and_use_original_utf8_offsets() {
        let text = "ffi e\u{301} 🐱";
        let line = edit_line(text);
        let expected = text
            .grapheme_indices(true)
            .map(|(byte, _)| byte)
            .chain(std::iter::once(text.len()))
            .collect::<Vec<_>>();
        assert_eq!(
            line.stops.iter().map(|(byte, _)| *byte).collect::<Vec<_>>(),
            expected
        );
        assert!(line.stops.windows(2).all(|pair| pair[0].1 < pair[1].1));
        assert!(line.glyphs.len() < 5);
    }

    #[test]
    fn shapes_a_ligature_and_resolves_fallback_in_its_atlas_cells() {
        let label = layout("office 🐱", 20.0, 2.0, false);
        assert!(
            label.len() < 7,
            "default OpenType ligatures should combine glyphs"
        );
        let fallback = fonts()[1].cell(0)[1] as f32;
        assert!(label.last().unwrap().texels[0][1] >= fallback);
        let missing = layout("\u{10ffff}", 10.0, 2.0, false);
        assert_eq!(missing, layout("\u{fffd}", 10.0, 2.0, false));
    }

    #[test]
    fn wraps_at_word_boundaries_and_breaks_long_words_by_grapheme() {
        let word = "Cafe\u{301}";
        let normal = layout(word, 8.0, 2.0, true);
        let wrapped = layout(&format!("{word} {word}"), 3.2, 4.0, true);
        assert_eq!(wrapped.len(), normal.len() * 2);
        for (first, second) in wrapped[..normal.len()].iter().zip(&wrapped[normal.len()..]) {
            assert!((second.min[1] - first.min[1] - LINE_HEIGHT).abs() < 1e-5);
        }
        assert_eq!(
            layout("e\u{301}", 0.1, 2.0, true),
            layout("é", 0.1, 2.0, true)
        );
    }
}
