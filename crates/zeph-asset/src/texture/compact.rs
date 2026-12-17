use anyhow::{Result, ensure};
use basisu::{TargetFormat, is_format_supported, uastc::bc4::encode_bc4};

use super::Texture;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompactTextureFormat {
    Bc1Srgb,
    Bc4Unorm,
    Bc5Unorm,
}

impl CompactTextureFormat {
    fn target(self) -> TargetFormat {
        match self {
            Self::Bc1Srgb => TargetFormat::Bc1Rgb,
            Self::Bc4Unorm => TargetFormat::Bc4R,
            Self::Bc5Unorm => TargetFormat::Bc5Rg,
        }
    }
}

impl Texture {
    pub fn opaque_basis_color(&self) -> bool {
        self.srgb()
            && self.meta.basis_source().is_some()
            && !self.meta.zstandard
            && basisu::Transcoder::new(self.ktx2()).is_ok_and(|decoder| !decoder.has_alpha())
    }

    pub fn compact_mip_bytes(&self, first_level: u32, format: CompactTextureFormat) -> Option<u64> {
        let meta = self.meta;
        if first_level >= meta.level_count || !meta.block_aligned(first_level) {
            return None;
        }
        let compatible = match format {
            CompactTextureFormat::Bc1Srgb => {
                meta.srgb && is_format_supported(format.target(), meta.basis_source()?)
            }
            CompactTextureFormat::Bc4Unorm | CompactTextureFormat::Bc5Unorm => !meta.srgb,
        };
        compatible.then(|| meta.payload_bytes(first_level, format.target()))
    }

    pub fn compact_mips(
        &self,
        first_level: u32,
        format: CompactTextureFormat,
    ) -> Result<Vec<Vec<u8>>> {
        ensure!(
            self.compact_mip_bytes(first_level, format).is_some(),
            "incompatible texture mip {first_level} for {format:?}"
        );
        self.decode_mips(first_level, format.target())
    }
}

// Basis BC5 uses red and alpha. glTF normals store X and Y in red and green.
pub(super) fn encode_channels(
    target: TargetFormat,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
) -> Vec<u8> {
    let channels = match target {
        TargetFormat::Bc4R => 1,
        TargetFormat::Bc5Rg => 2,
        _ => return pixels,
    };
    let (width, height) = (width as usize, height as usize);
    let mut blocks = Vec::with_capacity(width.div_ceil(4) * height.div_ceil(4) * channels * 8);
    for y in (0..height).step_by(4) {
        for x in (0..width).step_by(4) {
            for channel in 0..channels {
                let values = std::array::from_fn(|i| {
                    let row = (y + i / 4).min(height - 1);
                    let col = (x + i % 4).min(width - 1);
                    pixels[(row * width + col) * 4 + channel]
                });
                let mut block = [0; 8];
                encode_bc4(&mut block, &values);
                blocks.extend_from_slice(&block);
            }
        }
    }
    blocks
}

#[cfg(test)]
mod tests {
    use ktx2::{Header, LevelIndex, Reader};

    use super::*;
    use CompactTextureFormat::{Bc1Srgb, Bc4Unorm, Bc5Unorm};

    fn linear_rgba() -> Result<Texture> {
        let mut bytes = include_bytes!("../../tests/fixtures/odd-rgba.ktx2").to_vec();
        let mut header = Reader::new(bytes.as_slice())?.header();
        header.pixel_width = 12;
        header.pixel_height = 4;
        bytes[..Header::LENGTH].copy_from_slice(&header.as_bytes());
        for (index, (width, height)) in [(2, (3, 1)), (1, (6, 2)), (0, (12, 4))] {
            let size = (width * height * 4) as u64;
            let entry = LevelIndex {
                byte_offset: bytes.len() as u64,
                byte_length: size,
                uncompressed_byte_length: size,
            };
            let offset = Header::LENGTH + index * LevelIndex::LENGTH;
            bytes[offset..offset + LevelIndex::LENGTH].copy_from_slice(&entry.as_bytes());
            for y in 0..height {
                for x in 0..width {
                    bytes.extend_from_slice(&[80 + x * 4, 110 + y * 8, 250, 255]);
                }
            }
        }
        Texture::from_ktx2(bytes)
    }

    fn sample(block: &[u8], index: usize) -> u8 {
        let bits = u64::from_le_bytes(block.try_into().unwrap());
        let a = u16::from(block[0]);
        let b = u16::from(block[1]);
        match ((bits >> (16 + 3 * index)) & 7) as u16 {
            0 => a as u8,
            1 => b as u8,
            i => (((8 - i) * a + (i - 1) * b + 3) / 7) as u8,
        }
    }

    #[test]
    fn compact_basis_suffix_skips_corrupt_unrequested_zstd_levels() -> Result<()> {
        let mut bytes = include_bytes!("../../tests/fixtures/odd-uastc-zstd.ktx2").to_vec();
        let mut header = Reader::new(bytes.as_slice())?.header();
        // The 7x5 fixture has the same UASTC block counts as 8x8 at every level.
        header.pixel_width = 8;
        header.pixel_height = 8;
        bytes[..Header::LENGTH].copy_from_slice(&header.as_bytes());
        let full = Texture::from_ktx2(bytes.clone())?.compact_mips(0, Bc1Srgb)?;
        let end = Header::LENGTH + LevelIndex::LENGTH;
        let top = LevelIndex::from_bytes(bytes[Header::LENGTH..end].try_into()?);
        bytes[top.byte_offset as usize] ^= 1;
        let corrupt = Texture::from_ktx2(bytes)?;
        assert_eq!(corrupt.compact_mip_bytes(0, Bc1Srgb), Some(48));
        assert!(corrupt.compact_mips(0, Bc1Srgb).is_err());
        assert_eq!(corrupt.compact_mips(1, Bc1Srgb)?, full[1..]);
        Ok(())
    }

    #[test]
    fn compact_basis_normals_use_green_instead_of_alpha() -> Result<()> {
        let asset = crate::Asset::decode(include_bytes!(
            "../../../../projects/showcase/assets/texture/swatch-normal.zasset"
        ))?;
        let texture = Texture::decode(&asset)?;
        let rgba = texture.transcode(false)?;
        let bc5 = texture.compact_mips(0, Bc5Unorm)?;
        let mut distinct = false;
        for (index, pixel) in rgba.mips[0].as_chunks::<4>().0.iter().enumerate() {
            let x = index % rgba.width as usize;
            let y = index / rgba.width as usize;
            let block = (y / 4 * (rgba.width as usize / 4) + x / 4) * 16;
            let green = sample(&bc5[0][block + 8..block + 16], y % 4 * 4 + x % 4);
            assert!(green.abs_diff(pixel[1]) <= 19);
            distinct |= green.abs_diff(pixel[3]) > 19;
        }
        assert!(distinct);
        Ok(())
    }

    #[test]
    fn compact_linear_mips_keep_red_and_green_and_clamp_partial_blocks() -> Result<()> {
        let texture = linear_rgba()?;
        let raw = texture.transcode(true)?;
        assert!(!raw.bc7);
        assert_eq!(texture.compact_mip_bytes(0, Bc4Unorm), Some(48));
        assert_eq!(texture.compact_mip_bytes(0, Bc5Unorm), Some(96));
        assert_eq!(texture.compact_mip_bytes(1, Bc5Unorm), None);
        assert!(texture.compact_mips(1, Bc5Unorm).is_err());
        let red = texture.compact_mips(0, Bc4Unorm)?;
        let xy = texture.compact_mips(0, Bc5Unorm)?;
        for (level, (width, height)) in [(12usize, 4usize), (6, 2), (3, 1)].into_iter().enumerate()
        {
            assert_eq!(xy[level].len(), width.div_ceil(4) * 16);
            for (x, block) in xy[level].as_chunks::<16>().0.iter().enumerate() {
                assert_eq!(&red[level][x * 8..x * 8 + 8], &block[..8]);
                for i in 0..16 {
                    let row = (i / 4).min(height - 1);
                    let col = (x * 4 + i % 4).min(width - 1);
                    let offset = 4 * (row * width + col);
                    assert!(sample(&block[..8], i).abs_diff(raw.mips[level][offset]) <= 1);
                    assert!(sample(&block[8..], i).abs_diff(raw.mips[level][offset + 1]) <= 2);
                }
            }
        }
        Ok(())
    }
}
