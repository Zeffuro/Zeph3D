use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use basisu::{DecodeFlags, SourceFormat, TargetFormat, Transcoder, is_format_supported};
use ktx2::{ColorModel, Format, Reader, SupercompressionScheme, TransferFunction};

use crate::{Asset, AssetKind, MAX_FILE_BYTES};

mod compact;
mod zstandard;

pub use compact::CompactTextureFormat;

pub const MAX_TEXTURE_DIMENSION: u32 = 4096;
const MAX_DECODED_BYTES: u64 = 96 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Encoding {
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
    level_count: u32,
    srgb: bool,
    encoding: Encoding,
    zstandard: bool,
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
        let meta = inspect_ktx2(&ktx)?;
        Ok(Self {
            ktx: Arc::new(ktx),
            meta,
        })
    }

    pub fn decode(asset: &Asset<'_>) -> Result<Self> {
        let meta = Self::asset_metadata(asset)?;
        Ok(Self {
            ktx: Arc::new(asset.payload.to_vec()),
            meta,
        })
    }

    pub fn asset_srgb(asset: &Asset<'_>) -> Result<bool> {
        Ok(Self::asset_metadata(asset)?.srgb)
    }

    fn asset_metadata(asset: &Asset<'_>) -> Result<Metadata> {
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
        inspect_ktx2(asset.payload)
    }

    pub fn encoding(&self) -> Encoding {
        self.meta.encoding
    }

    pub fn srgb(&self) -> bool {
        self.meta.srgb
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.meta.width, self.meta.height]
    }

    pub fn mip_count(&self) -> u32 {
        self.meta.level_count
    }

    pub fn rgba8_payload_bytes(&self, first_level: u32) -> Option<u64> {
        let meta = self.meta;
        (meta.encoding == Encoding::Rgba8 && first_level < meta.level_count)
            .then(|| meta.payload_bytes(first_level, TargetFormat::Rgba32))
    }

    /// Returns whether the mip suffix uses BC7 and its total upload payload bytes.
    pub fn mip_payload_layout(&self, first_level: u32, prefer_bc7: bool) -> Option<(bool, u64)> {
        let meta = self.meta;
        (first_level < meta.level_count).then(|| {
            let bc7 = meta.uses_bc7(first_level, prefer_bc7);
            (bc7, meta.payload_bytes(first_level, default_target(bc7)))
        })
    }

    pub fn ktx2(&self) -> &[u8] {
        &self.ktx
    }

    pub fn transcode(&self, prefer_bc7: bool) -> Result<TexturePixels> {
        self.transcode_from(0, prefer_bc7)
    }

    pub fn transcode_from(&self, first_level: u32, prefer_bc7: bool) -> Result<TexturePixels> {
        ensure!(
            first_level < self.mip_count(),
            "texture mip {first_level} is out of range"
        );
        let bc7 = self.meta.uses_bc7(first_level, prefer_bc7);
        Ok(TexturePixels {
            width: (self.meta.width >> first_level).max(1),
            height: (self.meta.height >> first_level).max(1),
            srgb: self.srgb(),
            bc7,
            mips: self.decode_mips(first_level, default_target(bc7))?,
        })
    }

    fn decode_mips(&self, first_level: u32, target: TargetFormat) -> Result<Vec<Vec<u8>>> {
        let Metadata {
            width,
            height,
            level_count,
            zstandard,
            ..
        } = self.meta;
        let finish = |level: u32, bytes: Vec<u8>| {
            compact::encode_channels(
                target,
                (width >> level).max(1),
                (height >> level).max(1),
                bytes,
            )
        };
        if let Some(source_format) = self.meta.basis_source() {
            let inflated;
            let (source, start, decoder_size) = if zstandard {
                let reader = Reader::new(self.ktx.as_slice()).context("read UASTC mip levels")?;
                inflated = zstandard::inflate_uastc(&reader, first_level)?;
                (
                    inflated.as_slice(),
                    0,
                    (
                        (width >> first_level).max(1),
                        (height >> first_level).max(1),
                    ),
                )
            } else {
                (self.ktx.as_slice(), first_level, (width, height))
            };
            let decoder = Transcoder::new(source)
                .map_err(|error| anyhow::anyhow!("open Basis texture: {error:?}"))?;
            ensure!(
                decoder.source_format() == source_format
                    && decoder.base_dimensions() == decoder_size
                    && decoder.level_count() == level_count - first_level + start
                    && !decoder.is_video(),
                "invalid Basis 2D texture"
            );
            let decode_target = match target {
                TargetFormat::Bc4R | TargetFormat::Bc5Rg => TargetFormat::Rgba32,
                _ => target,
            };
            let flags = if target == TargetFormat::Bc1Rgb {
                DecodeFlags::HIGH_QUALITY | DecodeFlags::BC1_FORBID_THREE_COLOR_BLOCKS
            } else {
                DecodeFlags::NONE
            };
            (start..decoder.level_count())
                .enumerate()
                .map(|(index, level)| {
                    let original_level = first_level + index as u32;
                    let mip = decoder
                        .transcode(level, decode_target, flags)
                        .map_err(|error| {
                            anyhow::anyhow!("transcode Basis mip {original_level}: {error:?}")
                        })?;
                    let expected = target_bytes(width, height, original_level, decode_target);
                    ensure!(
                        mip.len() as u64 == expected,
                        "Basis mip {original_level} returned an invalid size"
                    );
                    Ok(finish(original_level, mip))
                })
                .collect()
        } else {
            let reader = Reader::new(self.ktx.as_slice()).context("read RGBA8 mip levels")?;
            reader
                .levels()
                .enumerate()
                .skip(first_level as usize)
                .map(|(index, mip)| {
                    if !zstandard {
                        return Ok(finish(index as u32, mip.data.to_vec()));
                    }
                    let mut pixels = vec![0; mip.uncompressed_byte_length as usize];
                    zstandard::inflate(mip.data, &mut pixels)
                        .with_context(|| format!("inflate RGBA8 mip {index}"))?;
                    Ok(finish(index as u32, pixels))
                })
                .collect()
        }
    }
}

fn inspect_ktx2(ktx: &[u8]) -> Result<Metadata> {
    ensure!(
        ktx.len() <= MAX_FILE_BYTES,
        "texture KTX2 exceeds the asset size limit"
    );
    let reader = Reader::new(ktx).context("parse KTX2 texture")?;
    Metadata::inspect(&reader)
}

impl Metadata {
    fn basis_source(self) -> Option<SourceFormat> {
        match self.encoding {
            Encoding::Rgba8 => None,
            Encoding::Uastc => Some(SourceFormat::UastcLdr),
            Encoding::Etc1s => Some(SourceFormat::Etc1s),
        }
    }

    fn uses_bc7(self, first_level: u32, prefer_bc7: bool) -> bool {
        prefer_bc7
            && self.block_aligned(first_level)
            && self
                .basis_source()
                .is_some_and(|source| is_format_supported(TargetFormat::Bc7Rgba, source))
    }

    fn block_aligned(self, first_level: u32) -> bool {
        (self.width >> first_level).max(1).is_multiple_of(4)
            && (self.height >> first_level).max(1).is_multiple_of(4)
    }

    fn payload_bytes(self, first_level: u32, target: TargetFormat) -> u64 {
        (first_level..self.level_count)
            .map(|level| target_bytes(self.width, self.height, level, target))
            .sum()
    }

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
        let zstandard = header.supercompression_scheme == Some(SupercompressionScheme::Zstandard);
        if zstandard {
            ensure!(
                header.index.sgd_byte_offset == 0 && header.index.sgd_byte_length == 0,
                "Zstandard KTX2 cannot contain supercompression global data"
            );
        }
        let (encoding, srgb) = match (header.format, header.supercompression_scheme) {
            (Some(Format::R8G8B8A8_SRGB), None | Some(SupercompressionScheme::Zstandard))
                if transfer == Some(TransferFunction::SRGB) =>
            {
                (Encoding::Rgba8, true)
            }
            (Some(Format::R8G8B8A8_UNORM), None | Some(SupercompressionScheme::Zstandard))
                if transfer == Some(TransferFunction::Linear) =>
            {
                (Encoding::Rgba8, false)
            }
            (None, None | Some(SupercompressionScheme::Zstandard))
                if reader.color_model() == Some(ColorModel::UASTC) =>
            {
                (Encoding::Uastc, srgb_transfer(transfer)?)
            }
            (None, Some(SupercompressionScheme::BasisLZ))
                if reader.color_model() == Some(ColorModel::ETC1S) =>
            {
                (Encoding::Etc1s, srgb_transfer(transfer)?)
            }
            _ => bail!(
                "unsupported KTX2 format, transfer function or supercompression (expected RGBA8, UASTC, or ETC1S)"
            ),
        };
        let mut decoded_size = 0;
        for (index, mip) in reader.levels().enumerate() {
            let index = index as u32;
            let rgba = mip_bytes(width, height, index, 1, 4);
            decoded_size += rgba;
            let expected = if encoding == Encoding::Uastc {
                mip_bytes(width, height, index, 4, 16)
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
                    mip.uncompressed_byte_length == expected
                        && if zstandard {
                            !mip.data.is_empty()
                        } else {
                            mip.data.len() as u64 == expected
                        },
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
            level_count: header.level_count,
            srgb,
            encoding,
            zstandard,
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

fn default_target(bc7: bool) -> TargetFormat {
    if bc7 {
        TargetFormat::Bc7Rgba
    } else {
        TargetFormat::Rgba32
    }
}

fn target_bytes(width: u32, height: u32, level: u32, target: TargetFormat) -> u64 {
    let block = if target.is_block_based() { 4 } else { 1 };
    mip_bytes(
        width,
        height,
        level,
        block,
        target.bytes_per_block_or_pixel() as u64,
    )
}

fn mip_bytes(width: u32, height: u32, level: u32, block: u32, size: u64) -> u64 {
    let blocks_x = (width >> level).max(1).div_ceil(block);
    let blocks_y = (height >> level).max(1).div_ceil(block);
    u64::from(blocks_x) * u64::from(blocks_y) * size
}

#[cfg(test)]
mod tests {
    use super::*;

    const ODD_RGBA: &[u8] = include_bytes!("../tests/fixtures/odd-rgba.ktx2");
    const ODD_UASTC: &[u8] = include_bytes!("../tests/fixtures/odd-uastc.ktx2");
    const ODD_RGBA_ZSTD: &[u8] = include_bytes!("../tests/fixtures/odd-rgba-zstd.ktx2");
    const ODD_UASTC_ZSTD: &[u8] = include_bytes!("../tests/fixtures/odd-uastc-zstd.ktx2");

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

    #[test]
    fn zstandard_preserves_every_odd_mip_and_the_original_payload() -> Result<()> {
        for (raw, compressed) in [(ODD_RGBA, ODD_RGBA_ZSTD), (ODD_UASTC, ODD_UASTC_ZSTD)] {
            let original = Texture::from_ktx2(raw.to_vec())?;
            let wrapped = Texture::from_ktx2(compressed.to_vec())?;
            assert_eq!(wrapped.ktx2(), compressed);
            assert_eq!(original.dimensions(), wrapped.dimensions());
            assert_eq!(original.srgb(), wrapped.srgb());
            let pixels = wrapped.transcode(true)?;
            assert!(!pixels.bc7);
            assert_eq!(pixels.mips, original.transcode(true)?.mips);
        }
        Ok(())
    }

    #[test]
    fn mip_suffix_keeps_odd_dimensions_and_exact_bytes() -> Result<()> {
        for fixture in [ODD_RGBA, ODD_UASTC, ODD_RGBA_ZSTD, ODD_UASTC_ZSTD] {
            let texture = Texture::from_ktx2(fixture.to_vec())?;
            let full = texture.transcode(false)?;
            for (level, dimensions) in [(1, [3, 2]), (2, [1, 1])] {
                let suffix = texture.transcode_from(level, true)?;
                assert_eq!([suffix.width, suffix.height], dimensions);
                assert_eq!(suffix.srgb, full.srgb);
                assert!(!suffix.bc7);
                assert_eq!(suffix.mips, full.mips[level as usize..]);
            }
            assert!(texture.transcode_from(texture.mip_count(), false).is_err());
        }
        Ok(())
    }

    #[test]
    fn mip_suffix_checks_bc7_alignment_at_its_new_base() -> Result<()> {
        let asset = Asset::decode(include_bytes!(
            "../../../projects/showcase/assets/texture/checker.zasset"
        ))?;
        let etc1s =
            Texture::from_ktx2(include_bytes!("../tests/fixtures/checker-etc1s.ktx2").to_vec())?;
        for texture in [Texture::decode(&asset)?, etc1s] {
            let full = texture.transcode(true)?;
            let suffix = texture.transcode_from(1, true)?;
            assert_eq!([suffix.width, suffix.height], [64, 64]);
            assert!(suffix.bc7);
            assert_eq!(suffix.mips, full.mips[1..]);

            let tail = texture.transcode_from(6, true)?;
            assert_eq!([tail.width, tail.height], [2, 2]);
            assert!(!tail.bc7);
            assert_eq!(tail.mips, texture.transcode(false)?.mips[6..]);
        }
        Ok(())
    }

    #[test]
    fn mip_suffix_skips_unrequested_zstandard_data() -> Result<()> {
        use ktx2::{Header, LevelIndex};

        for compressed in [ODD_RGBA_ZSTD, ODD_UASTC_ZSTD] {
            let raw = Texture::from_ktx2(compressed.to_vec())?.transcode(false)?;
            let mut corrupt = compressed.to_vec();
            let start = Header::LENGTH;
            let first =
                LevelIndex::from_bytes(corrupt[start..start + LevelIndex::LENGTH].try_into()?);
            corrupt[first.byte_offset as usize] ^= 1;
            let texture = Texture::from_ktx2(corrupt)?;
            assert_eq!(texture.mip_payload_layout(0, false), Some((false, 168)));
            assert!(texture.transcode(false).is_err());
            assert_eq!(texture.transcode_from(1, false)?.mips, raw.mips[1..]);
        }
        Ok(())
    }

    #[test]
    fn zstandard_rejects_wrong_declared_size_and_a_corrupt_tail_mip() -> Result<()> {
        use ktx2::{Header, LevelIndex};

        let mut wrong_size = ODD_RGBA_ZSTD.to_vec();
        let end = Header::LENGTH + LevelIndex::LENGTH;
        let mut first = LevelIndex::from_bytes(wrong_size[Header::LENGTH..end].try_into()?);
        first.uncompressed_byte_length += 1;
        wrong_size[Header::LENGTH..end].copy_from_slice(&first.as_bytes());
        assert!(Texture::from_ktx2(wrong_size).is_err());

        for compressed in [ODD_RGBA_ZSTD, ODD_UASTC_ZSTD] {
            let mut corrupt = compressed.to_vec();
            let start = Header::LENGTH + 2 * LevelIndex::LENGTH;
            let tail =
                LevelIndex::from_bytes(corrupt[start..start + LevelIndex::LENGTH].try_into()?);
            corrupt[tail.byte_offset as usize] ^= 1;
            assert!(Texture::from_ktx2(corrupt)?.transcode(false).is_err());
        }
        Ok(())
    }

    fn mip_sizes(pixels: &TexturePixels) -> Vec<usize> {
        pixels.mips.iter().map(Vec::len).collect()
    }
}
