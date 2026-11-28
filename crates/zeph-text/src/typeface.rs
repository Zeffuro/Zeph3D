use std::{error::Error, fmt};

use ab_glyph::{Font, FontVec, GlyphId, OutlinedGlyph, PxScale};
use harfrust::{FontRef, ShaperData};

use super::{ATLAS_SIZE, CELL, Glyph, GlyphSource, RASTER_EM};

const PROJECT_ATLAS_WIDTH: u32 = 2048;
const MAX_PROJECT_ATLAS_EDGE: u32 = 3072;

#[derive(Debug)]
pub enum TypefaceError {
    InvalidFont,
    AtlasTooLarge,
}

impl fmt::Display for TypefaceError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidFont => {
                "expected a valid single-face OpenType or TrueType font with glyph outlines"
            }
            Self::AtlasTooLarge => "font glyphs exceed the project UI atlas size limit",
        })
    }
}

impl Error for TypefaceError {}

pub struct Typeface {
    outline: FontVec,
    shaping: ShaperData,
    units: f32,
    atlas: Atlas,
}

impl Typeface {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, TypefaceError> {
        if !bytes.starts_with(b"OTTO") && !bytes.starts_with(b"\x00\x01\x00\x00") {
            return Err(TypefaceError::InvalidFont);
        }
        let outline = FontVec::try_from_vec(bytes).map_err(|_| TypefaceError::InvalidFont)?;
        let source = FontRef::new(outline.as_slice()).map_err(|_| TypefaceError::InvalidFont)?;
        let units = outline
            .units_per_em()
            .filter(|&value| value.is_finite() && value > 0.0)
            .ok_or(TypefaceError::InvalidFont)?;
        let shaping = ShaperData::new(&source);
        let atlas = Atlas::pack(&outline, units)?;
        Ok(Self {
            outline,
            shaping,
            units,
            atlas,
        })
    }

    pub fn dimensions(&self) -> [u32; 2] {
        self.atlas.size
    }

    pub fn rasterize(&self, mut write: impl FnMut(u32, u32, u8)) {
        self.atlas.rasterize(&self.outline, self.units, &mut write);
    }

    pub(super) fn view(&self) -> FaceView<'_> {
        FaceView {
            outline: &self.outline,
            source: FontRef::new(self.outline.as_slice()).expect("validated typeface"),
            shaping: &self.shaping,
            units: self.units,
            atlas: &self.atlas,
            glyph_source: GlyphSource::Project,
        }
    }
}

pub(super) struct FaceView<'a> {
    pub outline: &'a dyn Font,
    pub source: FontRef<'a>,
    pub shaping: &'a ShaperData,
    pub units: f32,
    pub atlas: &'a Atlas,
    pub glyph_source: GlyphSource,
}

impl FaceView<'_> {
    pub fn glyph(&self, id: u16, origin: [f32; 2]) -> Option<Glyph> {
        let glyph = self.atlas.glyphs.get(usize::from(id))?.as_ref()?;
        Some(Glyph {
            min: std::array::from_fn(|axis| glyph.min[axis] as f32 / glyph.em + origin[axis]),
            max: std::array::from_fn(|axis| glyph.max[axis] as f32 / glyph.em + origin[axis]),
            texels: [
                glyph.texel.map(|v| v as f32),
                std::array::from_fn(|axis| {
                    glyph.texel[axis] as f32 + (glyph.max[axis] - glyph.min[axis]) as f32
                }),
            ],
            source: self.glyph_source,
        })
    }
}

pub(super) struct Atlas {
    size: [u32; 2],
    glyphs: Box<[Option<Metrics>]>,
}

#[derive(Clone, Copy)]
struct Metrics {
    min: [i32; 2],
    max: [i32; 2],
    em: f32,
    texel: [u32; 2],
}

impl Metrics {
    fn outline(outline: &impl Font, units: f32, id: u16) -> Option<(Self, OutlinedGlyph)> {
        let (glyph, em) = outline_glyph(outline, units, id)?;
        let bounds = glyph.px_bounds();
        let min = [bounds.min.x as i32, bounds.min.y as i32];
        let max = [bounds.max.x as i32, bounds.max.y as i32];
        let result = Self {
            min,
            max,
            em,
            texel: [0; 2],
        };
        (result.width() > 0 && result.height() > 0).then_some((result, glyph))
    }

    fn width(self) -> u32 {
        self.max[0].saturating_sub(self.min[0]) as u32
    }

    fn height(self) -> u32 {
        self.max[1].saturating_sub(self.min[1]) as u32
    }
}

impl Atlas {
    pub fn builtin(outline: &impl Font, units: f32, first_cell: u32) -> Self {
        let columns = ATLAS_SIZE[0] / CELL;
        let glyphs = (0..outline.glyph_count())
            .map(|id| {
                let (mut metrics, _) = Metrics::outline(outline, units, id as u16)?;
                let cell = first_cell + id as u32;
                metrics.texel = [cell % columns * CELL + 1, cell / columns * CELL + 1];
                Some(metrics)
            })
            .collect();
        Self {
            size: ATLAS_SIZE,
            glyphs,
        }
    }

    fn pack(outline: &impl Font, units: f32) -> Result<Self, TypefaceError> {
        let mut glyphs: Vec<_> = (0..outline.glyph_count())
            .map(|id| Metrics::outline(outline, units, id as u16).map(|(metrics, _)| metrics))
            .collect();
        let mut indices: Vec<_> = glyphs
            .iter()
            .enumerate()
            .filter_map(|(id, glyph)| Some((std::cmp::Reverse(glyph.as_ref()?.height()), id)))
            .collect();
        if indices.is_empty() {
            return Err(TypefaceError::InvalidFont);
        }
        indices.sort_unstable();
        let (mut x, mut y, mut row_height) = (0, 0, 0);
        let mut width = 0;
        for (_, id) in indices {
            let glyph = glyphs[id].as_mut().expect("outlined glyph");
            let padded_width = glyph.width() + 2;
            let padded_height = glyph.height() + 2;
            if x + padded_width > PROJECT_ATLAS_WIDTH {
                x = 0;
                y += row_height;
                row_height = 0;
            }
            if y + padded_height > MAX_PROJECT_ATLAS_EDGE {
                return Err(TypefaceError::AtlasTooLarge);
            }
            glyph.texel = [x + 1, y + 1];
            x += padded_width;
            width = width.max(x);
            row_height = row_height.max(padded_height);
        }
        Ok(Self {
            size: [
                width.next_multiple_of(4),
                (y + row_height).next_multiple_of(4),
            ],
            glyphs: glyphs.into_boxed_slice(),
        })
    }

    pub fn rasterize(&self, outline: &impl Font, units: f32, write: &mut impl FnMut(u32, u32, u8)) {
        for (id, metrics) in self.glyphs.iter().enumerate() {
            let Some(metrics) = metrics else { continue };
            let (glyph, _) = outline_glyph(outline, units, id as u16).expect("outlined glyph");
            let [x, y] = metrics.texel;
            glyph.draw(|gx, gy, coverage| {
                write(x + gx, y + gy, (coverage * 255.0).round() as u8);
            });
        }
    }
}

fn outline_glyph(font: &impl Font, units: f32, id: u16) -> Option<(OutlinedGlyph, f32)> {
    let outline = |em| {
        let scale = PxScale::from(em * font.height_unscaled() / units);
        font.outline_glyph(GlyphId(id).with_scale(scale))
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
