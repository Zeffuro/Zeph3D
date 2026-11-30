use std::sync::OnceLock;

use ab_glyph::{Font, FontRef as OutlineFont};
use harfrust::{Direction, FontRef, ShaperData, UnicodeBuffer};
use unicode_segmentation::UnicodeSegmentation;

mod format;
mod typeface;

pub use format::{Alignment, Format};
use typeface::{Atlas, FaceView};
pub use typeface::{Typeface, TypefaceError};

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
    atlas: Atlas,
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
            let atlas = Atlas::builtin(&outline, units, cell);
            Face {
                outline,
                source,
                shaping,
                atlas,
                units,
            }
        })
    })
}

impl Face {
    fn view(&self) -> FaceView<'_> {
        FaceView {
            outline: &self.outline,
            source: self.source.clone(),
            shaping: &self.shaping,
            units: self.units,
            atlas: &self.atlas,
            glyph_source: GlyphSource::Bundled,
        }
    }
}

/// Visits the baked atlas texels. The bitmap UI occupies the upper-left 128×64 pixels.
pub fn rasterize(mut write: impl FnMut(u32, u32, u8)) {
    for face in fonts() {
        face.atlas.rasterize(&face.outline, face.units, &mut write);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphSource {
    Bundled,
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub texels: [[f32; 2]; 2],
    pub source: GlyphSource,
}

#[derive(Default)]
struct Line {
    glyphs: Vec<Glyph>,
    advance: f32,
    rtl: bool,
    clusters: Vec<(usize, f32)>,
}

fn supports(face: &FaceView<'_>, cluster: &str, direction: Direction) -> bool {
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

fn shape(
    faces: &[FaceView<'_>],
    text: &str,
    direction: Direction,
    place: bool,
    track: bool,
    format: Format,
) -> Line {
    let mut runs: Vec<(usize, Vec<(usize, &str)>)> = Vec::new();
    for (byte, cluster) in text.grapheme_indices(true) {
        let (font, cluster) = faces
            .iter()
            .position(|face| supports(face, cluster, direction))
            .map_or_else(
                || {
                    let replacement = "\u{fffd}";
                    let fallback = faces
                        .iter()
                        .position(|face| supports(face, replacement, direction));
                    (fallback.unwrap_or(0), replacement)
                },
                |font| (font, cluster),
            );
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
    let mut previous = None;
    let mut cluster_start = 0.0;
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
        let output = format.with_features(|features| shaper.shape(buffer, features));
        for (info, pos) in output.glyph_infos().iter().zip(output.glyph_positions()) {
            let cluster = info.cluster as usize;
            if previous != Some(cluster) {
                if previous.is_some() && format.letter_spacing != 0.0 {
                    line.advance = (line.advance + format.letter_spacing).max(cluster_start);
                }
                previous = Some(cluster);
                cluster_start = line.advance;
            }
            if track
                && line
                    .clusters
                    .last()
                    .is_none_or(|(previous, _)| *previous != cluster)
            {
                line.clusters.push((cluster, line.advance));
            }
            if place {
                let origin = [
                    line.advance + pos.x_offset as f32 / face.units,
                    1.0 - pos.y_offset as f32 / face.units,
                ];
                if let Some(glyph) = face.glyph(info.glyph_id as u16, origin) {
                    line.glyphs.push(glyph);
                }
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

fn fit(
    faces: &[FaceView<'_>],
    text: &str,
    width: f32,
    direction: Direction,
    wrap: bool,
    format: Format,
) -> (usize, Line) {
    if !wrap || shape(faces, text, direction, false, false, format).advance <= width {
        return (
            text.len(),
            shape(faces, text, direction, true, false, format),
        );
    }
    let fits = |end: &usize| {
        shape(
            faces,
            text[..*end].trim_end(),
            direction,
            false,
            false,
            format,
        )
        .advance
            <= width
    };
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
    (
        end,
        shape(
            faces,
            text[..end].trim_end(),
            direction,
            true,
            false,
            format,
        ),
    )
}

#[derive(Default)]
pub struct EditLine {
    pub glyphs: Vec<Glyph>,
    pub stops: Vec<(usize, f32)>,
}

/// Single-direction layout with caret positions in ems at UTF-8 grapheme starts and line end.
pub fn edit_line(text: &str) -> EditLine {
    edit_line_with_typeface(text, None)
}

/// Vertical bounds in ems relative to a baseline at y = 1.
pub fn edit_line_extents(typeface: Option<&Typeface>) -> [f32; 2] {
    let include = |bounds: [f32; 2], face: &dyn Font, units| {
        [
            bounds[0].min(1.0 - face.ascent_unscaled() / units),
            bounds[1].max(1.0 - face.descent_unscaled() / units),
        ]
    };
    static BUNDLED: OnceLock<[f32; 2]> = OnceLock::new();
    let bundled = *BUNDLED.get_or_init(|| {
        fonts().iter().fold([0.0, 1.0], |bounds, face| {
            include(bounds, &face.outline, face.units)
        })
    });
    typeface.map_or(bundled, |face| {
        let face = face.view();
        include(bundled, face.outline, face.units)
    })
}

pub fn edit_line_with_typeface(text: &str, typeface: Option<&Typeface>) -> EditLine {
    let [base, emoji] = fonts().each_ref().map(Face::view);
    let project;
    let bundled;
    let faces: &[_] = if let Some(face) = typeface {
        project = [face.view(), base, emoji];
        &project
    } else {
        bundled = [base, emoji];
        &bundled
    };
    let mut line = shape(
        faces,
        text,
        Direction::LeftToRight,
        true,
        true,
        Format::default(),
    );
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
    layout_with_typeface(text, width, height, wrap, None)
}

pub fn layout_with_typeface(
    text: &str,
    width: f32,
    height: f32,
    wrap: bool,
    typeface: Option<&Typeface>,
) -> Vec<Glyph> {
    layout_formatted(text, [width, height], wrap, typeface, Format::default())
}

/// Bounds and spacing are in ems.
pub fn layout_formatted(
    text: &str,
    [width, height]: [f32; 2],
    wrap: bool,
    typeface: Option<&Typeface>,
    format: Format,
) -> Vec<Glyph> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let [base, emoji] = fonts().each_ref().map(Face::view);
    let project_faces;
    let bundled_faces;
    let faces: &[_] = if let Some(face) = typeface {
        project_faces = [face.view(), base, emoji];
        &project_faces
    } else {
        bundled_faces = [base, emoji];
        &bundled_faces
    };
    let mut glyphs = Vec::new();
    let mut top = 0.0;
    for paragraph in text.split('\n') {
        let direction = direction(paragraph);
        let mut remaining = paragraph;
        loop {
            if top >= height {
                return glyphs;
            }
            let (end, line) = fit(faces, remaining, width, direction, wrap, format);
            let left = format.alignment.offset(width - line.advance, line.rtl);
            glyphs.extend(line.glyphs.into_iter().map(|mut glyph| {
                for point in [&mut glyph.min, &mut glyph.max] {
                    point[0] += left;
                    point[1] += top;
                }
                glyph
            }));
            top += (LINE_HEIGHT + format.line_spacing).max(0.25);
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
        assert_eq!(
            label.last().unwrap().texels,
            layout("🐱", 20.0, 2.0, false)[0].texels
        );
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

    #[test]
    fn project_font_uses_packed_glyphs_and_bundled_fallback() -> Result<(), TypefaceError> {
        let face = Typeface::from_bytes(FONT_DATA[0].to_vec())?;
        let [width, height] = face.dimensions();
        let mut coverage = vec![0; (width * height) as usize];
        face.rasterize(|x, y, alpha| coverage[(y * width + x) as usize] = alpha);

        let text = layout_with_typeface("Cafe\u{301} 🐱", 10.0, 2.0, true, Some(&face));
        assert_eq!(text.len(), 5);
        for glyph in &text[..4] {
            assert_eq!(glyph.source, GlyphSource::Project);
            let [[x0, y0], [x1, y1]] = glyph.texels.map(|point| point.map(|v| v as u32));
            assert!(x0 < x1 && x1 < width && y0 < y1 && y1 < height);
            assert!((y0..y1).any(|y| (x0..x1).any(|x| coverage[(y * width + x) as usize] > 0)));
        }
        assert_eq!(text[4].source, GlyphSource::Bundled);
        assert_eq!(text[4].texels, layout("🐱", 10.0, 2.0, false)[0].texels);
        Ok(())
    }
}
