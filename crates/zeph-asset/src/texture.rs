use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use basisu::{DecodeFlags, SourceFormat, TargetFormat, Transcoder};
use ktx2::{ColorModel, Format, Reader, SupercompressionScheme, TransferFunction};

use crate::{Asset, AssetKind, MAX_FILE_BYTES};

pub const MAX_TEXTURE_DIMENSION: u32 = 4096;
const MAX_DECODED_BYTES: u64 = 96 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Encoding {
    Rgba8,
    Uastc,
    Etc1s,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Texture {
    ktx: Arc<Vec<u8>>,
    meta: Metadata,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Metadata {
    width: u32,
    height: u32,
    srgb: bool,
    encoding: Encoding,
}

pub struct TexturePixels {
    pub width: u32,
    pub height: u32,
    pub srgb: bool,
    pub bc7: bool,
    pub mips: Vec<Vec<u8>>,
}

impl Texture {
    pub const SCHEMA_VERSION: u16 = 1;

    pub fn from_ktx2(ktx: Vec<u8>) -> Result<Self> {
        ensure!(
            ktx.len() <= MAX_FILE_BYTES,
            "texture KTX2 exceeds the asset size limit"
        );
        let reader = Reader::new(ktx.as_slice()).context("parse KTX2 texture")?;
        let meta = Metadata::inspect(&reader)?;
        Ok(Self {
            ktx: Arc::new(ktx),
            meta,
        })
    }

    pub fn decode(asset: &Asset<'_>) -> Result<Self> {
        ensure!(
            asset.kind == AssetKind::Texture,
            "asset {} is not a texture",
            asset.id
        );
        ensure!(
            asset.schema_version == Self::SCHEMA_VERSION,
            "unsupported texture schema version {}",
            asset.schema_version
        );
        Self::from_ktx2(asset.payload.to_vec())
    }

    pub fn srgb(&self) -> bool {
        self.meta.srgb
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.meta.width, self.meta.height]
    }

    pub fn ktx2(&self) -> &[u8] {
        &self.ktx
    }

    pub fn transcode(&self, prefer_bc7: bool) -> Result<TexturePixels> {
        let Metadata {
            width,
            height,
            srgb,
            encoding,
        } = self.meta;
        let can_use_bc7 = prefer_bc7 && width.is_multiple_of(4) && height.is_multiple_of(4);
        let (bc7, mips) = if encoding == Encoding::Rgba8 {
            let reader = Reader::new(self.ktx.as_slice()).context("read RGBA8 mip levels")?;
            (
                false,
                reader.levels().map(|mip| mip.data.to_vec()).collect(),
            )
        } else {
            let decoder = Transcoder::new(&self.ktx)
                .map_err(|error| anyhow::anyhow!("open Basis texture: {error:?}"))?;
            let source = if encoding == Encoding::Uastc {
                SourceFormat::UastcLdr
            } else {
                SourceFormat::Etc1s
            };
            ensure!(
                decoder.source_format() == source
                    && decoder.base_dimensions() == (width, height)
                    && !decoder.is_video(),
                "invalid Basis 2D texture"
            );
            let bc7 = can_use_bc7 && decoder.supports(TargetFormat::Bc7Rgba);
            let target = if bc7 {
                TargetFormat::Bc7Rgba
            } else {
                TargetFormat::Rgba32
            };
            let mips = (0..decoder.level_count())
                .map(|level| {
                    let mip = decoder
                        .transcode(level, target, DecodeFlags::NONE)
                        .map_err(|error| {
                            anyhow::anyhow!("transcode Basis mip {level}: {error:?}")
                        })?;
                    let expected = mip_bytes(width, height, level, if bc7 { 4 } else { 1 });
                    ensure!(
                        mip.len() as u64 == expected,
                        "Basis mip {level} returned an invalid size"
                    );
                    Ok(mip)
                })
                .collect::<Result<_>>()?;
            (bc7, mips)
        };
        Ok(TexturePixels {
            width,
            height,
            srgb,
            bc7,
            mips,
        })
    }
}

impl Metadata {
    fn inspect(reader: &Reader<&[u8]>) -> Result<Self> {
        let header = reader.header();
        let width = header.pixel_width;
        let height = header.pixel_height;
        ensure!(
            (1..=MAX_TEXTURE_DIMENSION).contains(&width)
                && (1..=MAX_TEXTURE_DIMENSION).contains(&height),
            "KTX2 must have bounded, positive 2D dimensions"
        );
        ensure!(
            header.pixel_depth == 0 && header.layer_count == 0 && header.face_count == 1,
            "KTX2 must contain a single 2D texture"
        );
        ensure!(header.type_size == 1, "unsupported KTX2 component size");
        let max_levels = u32::BITS - width.max(height).leading_zeros();
        ensure!(
            (1..=max_levels).contains(&header.level_count),
            "invalid KTX2 mip count or runtime mip generation requested"
        );
        for (key, value) in reader.key_value_data() {
            let value = value.strip_suffix(&[0]).unwrap_or(value);
            match key {
                "KTXorientation" => ensure!(value == b"rd", "KTX2 origin must be top-left (rd)"),
                "KTXswizzle" => ensure!(value == b"rgba", "unsupported KTX2 channel swizzle"),
                "KTXanimData" => bail!("animated KTX2 textures are not supported"),
                _ => {}
            }
        }
        let transfer = reader.transfer_function();
        let (encoding, srgb) = match (header.format, header.supercompression_scheme) {
            (Some(Format::R8G8B8A8_SRGB), None) if transfer == Some(TransferFunction::SRGB) => {
                (Encoding::Rgba8, true)
            }
            (Some(Format::R8G8B8A8_UNORM), None) if transfer == Some(TransferFunction::Linear) => {
                (Encoding::Rgba8, false)
            }
            (None, None) if reader.color_model() == Some(ColorModel::UASTC) => {
                (Encoding::Uastc, srgb_transfer(transfer)?)
            }
            (None, Some(SupercompressionScheme::BasisLZ))
                if reader.color_model() == Some(ColorModel::ETC1S) =>
            {
                (Encoding::Etc1s, srgb_transfer(transfer)?)
            }
            _ => bail!(
                "unsupported KTX2 format, transfer function or supercompression (expected RGBA8, UASTC without Zstandard, or ETC1S)"
            ),
        };
        let mut decoded_size = 0;
        for (index, mip) in reader.levels().enumerate() {
            let index = index as u32;
            let rgba = mip_bytes(width, height, index, 1);
            decoded_size += rgba;
            let expected = if encoding == Encoding::Uastc {
                mip_bytes(width, height, index, 4)
            } else {
                rgba
            };
            if encoding == Encoding::Etc1s {
                ensure!(
                    !mip.data.is_empty() && mip.uncompressed_byte_length == 0,
                    "invalid BasisLZ mip {index}"
                );
            } else {
                ensure!(
                    mip.data.len() as u64 == expected && mip.uncompressed_byte_length == expected,
                    "invalid KTX2 byte length for mip {index}"
                );
            }
        }
        ensure!(
            decoded_size <= MAX_DECODED_BYTES,
            "decoded KTX2 mip chain exceeds the size limit"
        );
        Ok(Self {
            width,
            height,
            srgb,
            encoding,
        })
    }
}

fn srgb_transfer(transfer: Option<TransferFunction>) -> Result<bool> {
    match transfer {
        Some(TransferFunction::SRGB) => Ok(true),
        Some(TransferFunction::Linear) => Ok(false),
        _ => bail!("unsupported KTX2 transfer function"),
    }
}

fn mip_bytes(width: u32, height: u32, level: u32, block: u32) -> u64 {
    let blocks_x = (width >> level).max(1).div_ceil(block);
    let blocks_y = (height >> level).max(1).div_ceil(block);
    let size = if block == 4 { 16 } else { 4 };
    u64::from(blocks_x) * u64::from(blocks_y) * size
}

#[cfg(test)]
mod tests {
    use super::*;

    const ODD_RGBA: &[u8] = include_bytes!("../tests/fixtures/odd-rgba.ktx2");
    const ODD_UASTC: &[u8] = include_bytes!("../tests/fixtures/odd-uastc.ktx2");

    #[test]
    fn odd_dimensions_keep_all_mips_in_rgba8() -> Result<()> {
        for (fixture, srgb) in [(ODD_RGBA, false), (ODD_UASTC, true)] {
            let texture = Texture::from_ktx2(fixture.to_vec())?;
            assert_eq!(texture.dimensions(), [7, 5]);
            let pixels = texture.transcode(true)?;
            assert!(!pixels.bc7);
            assert_eq!(pixels.srgb, srgb);
            assert_eq!(mip_sizes(&pixels), [140, 24, 4]);
        }
        Ok(())
    }

    #[test]
    fn showcase_basis_has_usable_bc7_and_rgba8_mips() -> Result<()> {
        let asset = Asset::decode(include_bytes!(
            "../../../projects/showcase/assets/texture/checker.zasset"
        ))?;
        let texture = Texture::decode(&asset)?;
        assert_eq!(texture.dimensions(), [128, 128]);
        let compressed = texture.transcode(true)?;
        assert!(compressed.bc7 && compressed.srgb);
        assert_eq!(
            mip_sizes(&compressed),
            [16384, 4096, 1024, 256, 64, 16, 16, 16]
        );
        let fallback = texture.transcode(false)?;
        assert!(!fallback.bc7 && fallback.srgb);
        assert_eq!(
            mip_sizes(&fallback),
            [65536, 16384, 4096, 1024, 256, 64, 16, 4]
        );
        for (x, y, channel) in [(4, 4, 0), (124, 4, 1), (4, 124, 2)] {
            let start = (y * 128 + x) * 4;
            let pixel = &fallback.mips[0][start..start + 4];
            assert!(
                pixel[channel] > 170,
                "unexpected corner color at ({x}, {y}): {pixel:?}"
            );
            assert!(
                pixel[..3].iter().enumerate().all(|(i, value)| {
                    i == channel || pixel[channel].saturating_sub(*value) > 40
                })
            );
            assert_eq!(pixel[3], 255);
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_size_before_decoding() {
        let mut malformed = ODD_UASTC.to_vec();
        malformed[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Texture::from_ktx2(malformed).is_err());

        let mut malformed = ODD_RGBA.to_vec();
        malformed[96..104].copy_from_slice(&1_u64.to_le_bytes());
        assert!(Texture::from_ktx2(malformed).is_err());
    }

    fn mip_sizes(pixels: &TexturePixels) -> Vec<usize> {
        pixels.mips.iter().map(Vec::len).collect()
    }
}
