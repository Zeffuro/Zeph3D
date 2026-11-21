use anyhow::{Context, Result, ensure};
use zeph_rhi::Extent;

pub const CELL_WIDTH: u32 = 8;
pub const CELL_HEIGHT: u32 = 10;

const BACKGROUND: [u8; 4] = [9, 14, 21, 255];
const GLYPHS: [[u8; 7]; 10] = [
    [0, 0, 0, 0, 0, 0, 0],                         // space
    [0, 0, 0, 0, 0, 0b00100, 0b00100],             // .
    [0, 0b00100, 0b00100, 0, 0b00100, 0b00100, 0], // :
    [0, 0, 0, 0b11111, 0b11111, 0, 0],             // -
    [0, 0b11111, 0b11111, 0, 0b11111, 0b11111, 0], // =
    [
        0b00100, 0b01110, 0b01110, 0b11111, 0b01110, 0b01110, 0b00100,
    ], // +
    [
        0b10101, 0b01110, 0b01110, 0b11111, 0b01110, 0b01110, 0b10101,
    ], // *
    [
        0b01010, 0b01010, 0b11111, 0b11111, 0b01010, 0b11111, 0b01010,
    ], // #
    [
        0b11001, 0b11011, 0b00110, 0b01100, 0b11000, 0b11011, 0b10011,
    ], // %
    [
        0b01110, 0b11011, 0b10111, 0b11111, 0b10111, 0b11000, 0b01111,
    ], // @
];

pub fn resolve(cells: Extent, srgb: &[u8]) -> Result<(Extent, Vec<u8>)> {
    let output = Extent {
        width: cells
            .width
            .checked_mul(CELL_WIDTH)
            .context("ASCII output width overflow")?,
        height: cells
            .height
            .checked_mul(CELL_HEIGHT)
            .context("ASCII output height overflow")?,
    };
    ensure!(
        output.has_area() && output.width <= 4096 && output.height <= 4096,
        "ASCII output dimensions outside 1..=4096"
    );
    ensure!(
        srgb.len() == cells.width as usize * cells.height as usize * 4,
        "ASCII input must be packed RGBA8 cells"
    );
    let mut image = Vec::with_capacity(output.width as usize * output.height as usize * 4);
    for _ in 0..output.width * output.height {
        image.extend(BACKGROUND);
    }
    for (index, &[r, g, b, _]) in srgb.as_chunks::<4>().0.iter().enumerate() {
        let luma = (54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b)) / 256;
        let glyph = GLYPHS[((luma.saturating_sub(40) * 9 + 107) / 215) as usize];
        let x = index % cells.width as usize * CELL_WIDTH as usize + 1;
        let y = index / cells.width as usize * CELL_HEIGHT as usize + 1;
        let ink = [lift(r), lift(g), lift(b), 255];
        for (row, bits) in glyph.into_iter().enumerate() {
            for column in 0..5 {
                if bits & (1 << (4 - column)) != 0 {
                    let pixel = ((y + row) * output.width as usize + x + column) * 4;
                    image[pixel..pixel + 4].copy_from_slice(&ink);
                }
            }
        }
    }
    Ok((output, image))
}

fn lift(channel: u8) -> u8 {
    channel + (255 - channel) / 5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_resolve_preserves_cell_order_and_color() -> Result<()> {
        let cells = Extent {
            width: 2,
            height: 2,
        };
        let colors = [
            0, 0, 0, 255, 255, 255, 255, 255, 0, 255, 0, 255, 0, 0, 0, 255,
        ];
        let (extent, pixels) = resolve(cells, &colors)?;
        assert_eq!(
            extent,
            Extent {
                width: 16,
                height: 20
            }
        );
        for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (index % 16, index / 16);
            if (x < 8) == (y < 10) {
                assert_eq!(*pixel, BACKGROUND);
            }
        }
        assert!(pixels.as_chunks::<4>().0.contains(&[255; 4]));
        assert!(pixels.as_chunks::<4>().0.contains(&[51, 255, 51, 255]));
        assert!(resolve(cells, &colors[..12]).is_err());
        Ok(())
    }
}
