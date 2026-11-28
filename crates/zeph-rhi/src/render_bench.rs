use anyhow::{Result, ensure};

use crate::Extent;

pub const SHADER: &str = include_str!("../shaders/benchmark/render_bench.wgsl");
pub const UNIFORM_SIZE: u64 = 16;
pub const UNIFORM_STRIDE: u64 = 256;
pub const TARGET_WIDTH: u32 = 512;
pub const MAX_DRAWS: u32 = 100_000;

#[derive(Clone, Copy)]
pub struct Workload {
    draws: u32,
}

impl Workload {
    pub fn new(draws: u32) -> Result<Self> {
        ensure!(
            (1..=MAX_DRAWS).contains(&draws),
            "render benchmark draws must be in 1..={MAX_DRAWS}"
        );
        Ok(Self { draws })
    }

    pub fn draws(self) -> u32 {
        self.draws
    }

    pub fn extent(self) -> Extent {
        Extent {
            width: TARGET_WIDTH,
            height: self.draws.div_ceil(TARGET_WIDTH),
        }
    }

    #[inline]
    pub fn coordinate(index: u32) -> (u32, u32) {
        (index % TARGET_WIDTH, index / TARGET_WIDTH)
    }

    #[inline]
    pub fn offset(self, index: u32, rotation: u32) -> u64 {
        let draws = u64::from(self.draws);
        (u64::from(index) + u64::from(rotation)) % draws * UNIFORM_STRIDE
    }

    pub fn uniform_bytes(self) -> Vec<u8> {
        let mut bytes = vec![0; self.draws as usize * UNIFORM_STRIDE as usize];
        let (records, _) = bytes.as_chunks_mut::<{ UNIFORM_STRIDE as usize }>();
        for (index, record) in records.iter_mut().enumerate() {
            let color = Self::pixel(index as u32).map(|channel| f32::from(channel) / 255.0);
            record[..UNIFORM_SIZE as usize].copy_from_slice(bytemuck::bytes_of(&color));
        }
        bytes
    }

    pub fn verify(self, pixels: &[u8], rotation: u32) -> Result<()> {
        let extent = self.extent();
        let (colors, tail) = pixels.as_chunks::<4>();
        ensure!(
            tail.is_empty() && colors.len() == (extent.width * extent.height) as usize,
            "render benchmark readback has the wrong size"
        );
        for (index, &actual) in colors.iter().enumerate() {
            let index = index as u32;
            let expected = if index < self.draws {
                Self::pixel((index + rotation % self.draws) % self.draws)
            } else {
                [0; 4]
            };
            ensure!(
                actual == expected,
                "render benchmark pixel {index} expected {expected:?}, got {actual:?}"
            );
        }
        Ok(())
    }

    fn pixel(index: u32) -> [u8; 4] {
        (index | 0xff00_0000).to_le_bytes()
    }
}

#[derive(Clone, Copy)]
pub struct Sample {
    pub pipeline_ns: u64,
    pub bindings_ns: u64,
    pub recording_ns: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_covers_rotated_bindings_and_the_unused_row_tail() -> Result<()> {
        let workload = Workload::new(513)?;
        assert_eq!(workload.extent().height, 2);
        assert_eq!(Workload::coordinate(512), (0, 1));
        assert_eq!(workload.offset(512, 1), 0);
        let mut pixels = vec![0; 512 * 2 * 4];
        for index in 0..513 {
            let slot = (index as u32 + 1) % 513;
            pixels[index * 4..index * 4 + 4].copy_from_slice(&(slot | 0xff00_0000).to_le_bytes());
        }
        workload.verify(&pixels, 1)?;
        assert!(workload.verify(&pixels, 0).is_err());
        pixels[513 * 4 + 3] = 255;
        assert!(workload.verify(&pixels, 1).is_err());
        Ok(())
    }
}
