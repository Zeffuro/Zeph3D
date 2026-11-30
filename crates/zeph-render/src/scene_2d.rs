use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, MAX_TEXTURE_DIMENSION};
use zeph_rhi::{Extent, MAX_VERTICES, Vertex};

use super::geometry::{QUAD_VERTICES, append_textured_quad};

mod radiance;
use radiance::Radiance;

const MAX_QUADS: usize = MAX_VERTICES / QUAD_VERTICES;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scene2d {
    canvas_size: [f32; 2],
    pub(super) atlas: Atlas,
    #[serde(default)]
    tile_layers: Vec<TileLayer>,
    #[serde(default)]
    sprites: Vec<Sprite>,
    font: Option<BitmapFont>,
    #[serde(default)]
    text_runs: Vec<TextRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    radiance_cascades: Option<Radiance>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Atlas {
    pub(super) asset: AssetId,
    grid: [u32; 2],
    cell_size: [u32; 2],
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TileLayer {
    origin: [f32; 2],
    grid: [u32; 2],
    tile_size: [f32; 2],
    tiles: Vec<Option<u32>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Sprite {
    position: [f32; 2],
    size: [f32; 2],
    tile: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BitmapFont {
    first_tile: u32,
    first_ascii: u8,
    glyph_count: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TextRun {
    position: [f32; 2],
    glyph_size: [f32; 2],
    text: String,
}

impl Scene2d {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            positive_size(self.canvas_size),
            "canvas size must be positive and finite"
        );
        self.atlas.expected_dimensions()?;
        if let Some(radiance) = &self.radiance_cascades {
            radiance.validate(self.canvas_size)?;
        }

        let mut quads = self.sprites.len();
        for layer in &self.tile_layers {
            ensure!(finite(layer.origin), "tile layer origin must be finite");
            ensure!(
                positive_size(layer.tile_size),
                "tile size must be positive and finite"
            );
            let count = u64::from(layer.grid[0]) * u64::from(layer.grid[1]);
            ensure!(
                count != 0 && usize::try_from(count).ok() == Some(layer.tiles.len()),
                "tile layer cells must match a positive grid size"
            );
            for &tile in layer.tiles.iter().flatten() {
                self.atlas.validate_tile(tile)?;
                quads = quads.saturating_add(1);
            }
        }
        for sprite in &self.sprites {
            ensure!(finite(sprite.position), "sprite position must be finite");
            ensure!(
                positive_size(sprite.size),
                "sprite size must be positive and finite"
            );
            self.atlas.validate_tile(sprite.tile)?;
        }
        ensure!(
            self.text_runs.is_empty() || self.font.is_some(),
            "text runs require a bitmap font"
        );
        if let Some(font) = &self.font {
            font.validate(&self.atlas)?;
            for (index, run) in self.text_runs.iter().enumerate() {
                let count = run
                    .validate(font)
                    .with_context(|| format!("invalid text run {index}"))?;
                quads = quads.saturating_add(count);
            }
        }
        ensure!(
            quads <= MAX_QUADS,
            "tile, sprite and text batch exceeds the {MAX_QUADS} quad limit"
        );
        Ok(())
    }

    pub(super) fn validate_texture(&self, dimensions: [u32; 2]) -> Result<()> {
        let expected = self.atlas.expected_dimensions()?;
        ensure!(
            dimensions == expected,
            "atlas {} expects {}x{}, but texture is {}x{}",
            self.atlas.asset,
            expected[0],
            expected[1],
            dimensions[0],
            dimensions[1]
        );
        Ok(())
    }

    fn quads(&self) -> impl Iterator<Item = Quad> + '_ {
        self.tile_layers
            .iter()
            .flat_map(TileLayer::quads)
            .chain(self.sprites.iter().map(|sprite| Quad {
                position: sprite.position.map(f64::from),
                size: sprite.size.map(f64::from),
                tile: sprite.tile,
            }))
            .chain(
                self.font
                    .iter()
                    .flat_map(|font| self.text_runs.iter().flat_map(|run| run.quads(font))),
            )
    }

    pub(super) fn append_vertices(&self, extent: Extent, vertices: &mut Vec<Vertex>) {
        if !extent.has_area() {
            return;
        }
        let projection = CanvasProjection::new(self.canvas_size, extent);
        for (index, quad) in self.quads().enumerate() {
            // Reverse depth preserves painter order through the shared opaque draw pipeline.
            let depth = (index + 1) as f32 / (MAX_QUADS + 1) as f32;
            projection.append_quad(quad, &self.atlas, depth, vertices);
        }
    }

    pub(super) fn radiance_2d<'a>(
        &self,
        extent: Extent,
        elapsed: std::time::Duration,
        blocks: &'a mut Vec<zeph_rhi::radiance_2d::Block>,
    ) -> Option<zeph_rhi::radiance_2d::Lighting<'a>> {
        self.radiance_cascades
            .as_ref()
            .map(|radiance| radiance.sample(self.canvas_size, extent, elapsed, blocks))
    }
}

impl BitmapFont {
    fn validate(&self, atlas: &Atlas) -> Result<()> {
        ensure!(
            (b'!'..=b'~').contains(&self.first_ascii)
                && (1..=u32::from(b'~' - self.first_ascii) + 1).contains(&self.glyph_count),
            "bitmap font glyphs must cover a non-empty range in ASCII 33..=126"
        );
        let last_tile = self
            .first_tile
            .checked_add(self.glyph_count - 1)
            .context("bitmap font glyph range overflows the atlas index")?;
        atlas
            .validate_tile(last_tile)
            .context("bitmap font glyph range must fit the atlas")
    }

    fn tile(&self, character: char) -> Option<u32> {
        (character as u32)
            .checked_sub(u32::from(self.first_ascii))
            .filter(|&offset| offset < self.glyph_count)
            .map(|offset| self.first_tile + offset)
    }
}

impl TextRun {
    fn validate(&self, font: &BitmapFont) -> Result<usize> {
        ensure!(finite(self.position), "text position must be finite");
        ensure!(
            positive_size(self.glyph_size),
            "glyph size must be positive and finite"
        );
        let mut count = 0;
        for character in self.text.lines().flat_map(str::chars) {
            if character != ' ' {
                ensure!(
                    font.tile(character).is_some(),
                    "character {character:?} has no bitmap glyph"
                );
                count += 1;
            }
        }
        Ok(count)
    }

    fn quads<'a>(&'a self, font: &'a BitmapFont) -> impl Iterator<Item = Quad> + 'a {
        let size = self.glyph_size.map(f64::from);
        let origin = self.position.map(f64::from);
        self.text.lines().enumerate().flat_map(move |(row, line)| {
            line.chars()
                .enumerate()
                .filter_map(move |(column, character)| {
                    let tile = font.tile(character)?;
                    Some(Quad {
                        position: [
                            origin[0] + column as f64 * size[0],
                            origin[1] + row as f64 * size[1],
                        ],
                        size,
                        tile,
                    })
                })
        })
    }
}

impl Atlas {
    fn expected_dimensions(&self) -> Result<[u32; 2]> {
        let axis = |index: usize| {
            self.grid[index]
                .checked_mul(self.cell_size[index])
                .filter(|size| (1..=MAX_TEXTURE_DIMENSION).contains(size))
                .context("atlas dimensions must be positive and fit the maximum texture size")
        };
        Ok([axis(0)?, axis(1)?])
    }

    fn validate_tile(&self, tile: u32) -> Result<()> {
        let count = u64::from(self.grid[0]) * u64::from(self.grid[1]);
        ensure!(
            u64::from(tile) < count,
            "tile index {tile} outside atlas range 0..{count}"
        );
        Ok(())
    }

    fn axis_uv(&self, axis: usize, cell: u32, fraction: f64) -> f32 {
        let cell_size = f64::from(self.cell_size[axis]);
        let first = f64::from(cell) * cell_size + 0.5;
        ((first + fraction * (cell_size - 1.0)) / (f64::from(self.grid[axis]) * cell_size)) as f32
    }
}

#[derive(Clone, Copy)]
struct Quad {
    position: [f64; 2],
    size: [f64; 2],
    tile: u32,
}

impl TileLayer {
    fn quads(&self) -> impl Iterator<Item = Quad> + '_ {
        let size = self.tile_size.map(f64::from);
        let origin = self.origin.map(f64::from);
        self.tiles
            .iter()
            .enumerate()
            .filter_map(move |(index, tile)| {
                let tile = (*tile)?;
                let width = self.grid[0] as usize;
                Some(Quad {
                    position: [
                        origin[0] + (index % width) as f64 * size[0],
                        origin[1] + (index / width) as f64 * size[1],
                    ],
                    size,
                    tile,
                })
            })
    }
}

struct CanvasProjection {
    size: [f64; 2],
    half_clip: [f64; 2],
}

impl CanvasProjection {
    fn new(size: [f32; 2], extent: Extent) -> Self {
        let size = size.map(f64::from);
        let scale_x = f64::from(extent.width) / size[0];
        let scale_y = f64::from(extent.height) / size[1];
        let scale = scale_x.min(scale_y);
        Self {
            size,
            half_clip: [scale / scale_x, scale / scale_y],
        }
    }

    fn append_quad(&self, quad: Quad, atlas: &Atlas, depth: f32, vertices: &mut Vec<Vertex>) {
        let [x, y] = quad.position;
        let [width, height] = quad.size;
        let clip_left = x.max(0.0);
        let clip_top = y.max(0.0);
        let clip_right = (x + width).min(self.size[0]);
        let clip_bottom = (y + height).min(self.size[1]);
        if clip_left >= clip_right || clip_top >= clip_bottom {
            return;
        }

        let col = quad.tile % atlas.grid[0];
        let row = quad.tile / atlas.grid[0];
        let uv_left = atlas.axis_uv(0, col, (clip_left - x) / width);
        let uv_right = atlas.axis_uv(0, col, (clip_right - x) / width);
        let uv_top = atlas.axis_uv(1, row, (clip_top - y) / height);
        let uv_bottom = atlas.axis_uv(1, row, (clip_bottom - y) / height);
        let clip_x = |value| ((2.0 * value / self.size[0] - 1.0) * self.half_clip[0]) as f32;
        let clip_y = |value| ((1.0 - 2.0 * value / self.size[1]) * self.half_clip[1]) as f32;
        let left = clip_x(clip_left);
        let top = clip_y(clip_top);
        let right = clip_x(clip_right);
        let bottom = clip_y(clip_bottom);
        let corners = [
            ([left, top, depth, 1.0], [uv_left, uv_top]),
            ([left, bottom, depth, 1.0], [uv_left, uv_bottom]),
            ([right, bottom, depth, 1.0], [uv_right, uv_bottom]),
            ([right, top, depth, 1.0], [uv_right, uv_top]),
        ];
        append_textured_quad(corners, vertices);
    }
}

fn finite(point: [f32; 2]) -> bool {
    point.into_iter().all(f32::is_finite)
}

fn positive_size(size: [f32; 2]) -> bool {
    finite(size) && size.into_iter().all(|axis| axis > 0.0)
}

#[cfg(test)]
mod tests;
