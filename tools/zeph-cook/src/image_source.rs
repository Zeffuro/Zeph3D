use std::io::Cursor;

use anyhow::{Context, Result};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, Limits, RgbaImage,
    codecs::{jpeg::JpegDecoder, png::PngDecoder},
};
use zeph_asset::{MAX_FILE_BYTES, MAX_TEXTURE_DIMENSION};

use crate::rgba_ktx;

pub fn format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some(ImageFormat::Png),
        [0xff, 0xd8, 0xff, ..] => Some(ImageFormat::Jpeg),
        _ => None,
    }
}

pub fn decode(
    bytes: &[u8],
    format: ImageFormat,
    texture_budget: usize,
    label: &str,
) -> Result<RgbaImage> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_TEXTURE_DIMENSION);
    limits.max_image_height = Some(MAX_TEXTURE_DIMENSION);
    limits.max_alloc = Some(2 * MAX_FILE_BYTES as u64);
    let file = Cursor::new(bytes);
    match format {
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(file, limits.clone())
                .with_context(|| format!("read {label} PNG header or dimensions"))?;
            decode_pixels(decoder, limits, texture_budget, label)
        }
        ImageFormat::Jpeg => {
            let decoder =
                JpegDecoder::new(file).with_context(|| format!("read {label} JPEG header"))?;
            decode_pixels(decoder, limits, texture_budget, label)
        }
        _ => anyhow::bail!("unsupported {label} image format {format:?}"),
    }
}

fn decode_pixels(
    mut decoder: impl ImageDecoder,
    mut limits: Limits,
    texture_budget: usize,
    label: &str,
) -> Result<RgbaImage> {
    let (width, height) = decoder.dimensions();
    limits
        .check_dimensions(width, height)
        .with_context(|| format!("{label} image dimensions exceed the texture limit"))?;
    rgba_ktx::check_size(width, height, texture_budget)?;
    limits
        .reserve(decoder.total_bytes())
        .with_context(|| format!("{label} image pixels exceed the decode budget"))?;
    decoder.set_limits(limits)?;
    let pixels = DynamicImage::from_decoder(decoder)
        .with_context(|| format!("decode {label} image pixels"))?;
    Ok(pixels.into_rgba8())
}
