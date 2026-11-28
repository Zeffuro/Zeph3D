use crate::Extent;

pub const CELL_WIDTH: u32 = 8;
pub const CELL_HEIGHT: u32 = 10;
pub const BACKGROUND: [u8; 4] = [9, 14, 21, 255];
pub const SHADER: &str = include_str!("../shaders/ascii/resolve.wgsl");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Color,
    Depth,
    Contour,
}

impl Source {
    pub const fn cell(self) -> Extent {
        Extent {
            width: match self {
                Self::Contour => 10,
                Self::Color | Self::Depth => CELL_WIDTH,
            },
            height: CELL_HEIGHT,
        }
    }

    pub const fn grid(self, extent: Extent) -> Extent {
        let cell = self.cell();
        Extent {
            width: extent.width.div_ceil(cell.width),
            height: extent.height.div_ceil(cell.height),
        }
    }

    pub fn glyph_uniform(self) -> [u32; 80] {
        let mut rows = [0; 80];
        let cell = self.cell();
        rows[..4].copy_from_slice(&[cell.width, cell.height, 0, 0]);
        rows[4..8].copy_from_slice(&BACKGROUND.map(u32::from));
        for (dest, source) in rows[8..].iter_mut().zip(GLYPHS.iter().flatten()) {
            *dest = u32::from(*source);
        }
        rows
    }
}

pub const GLYPHS: [[u8; 7]; 10] = [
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

pub const fn grid(extent: Extent) -> Extent {
    Source::Color.grid(extent)
}

pub fn glyph_uniform() -> [u32; 80] {
    Source::Color.glyph_uniform()
}
