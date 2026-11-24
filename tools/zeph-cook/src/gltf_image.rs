use std::{borrow::Cow, io::Cursor};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, Limits, RgbaImage,
    codecs::{jpeg::JpegDecoder, png::PngDecoder},
};
use zeph_asset::{MAX_FILE_BYTES, MAX_TEXTURE_DIMENSION};

use crate::{gltf_source::SourceDocument, rgba_ktx};

pub fn decode(
    source: &mut SourceDocument,
    index: usize,
    remaining_source_bytes: &mut usize,
    texture_budget: usize,
) -> Result<RgbaImage> {
    let root = source.model.as_json();
    let image = root.images.get(index).context("unknown glTF image")?;
    let mime = image.mime_type.as_ref().map(|mime| mime.0.as_str());
    let (bytes, mime) = match (&image.uri, image.buffer_view) {
        (Some(uri), None) if uri.starts_with("data:") => {
            let (header, bytes) = uri.split_once(',').context("invalid glTF image data URI")?;
            let embedded_mime = header
                .strip_prefix("data:")
                .and_then(|header| header.strip_suffix(";base64"))
                .context("glTF image data URIs must declare a MIME type and use base64")?;
            ensure!(
                mime.is_none_or(|mime| mime == embedded_mime),
                "glTF image MIME type differs from its data URI"
            );
            mime_format(embedded_mime)?;
            let base64 = percent_encoding::percent_decode_str(bytes)
                .decode_utf8()
                .context("decode embedded glTF image URI")?;
            let bytes = STANDARD
                .decode(base64.as_bytes())
                .context("decode embedded glTF image")?;
            (Cow::Owned(bytes), Some(embedded_mime))
        }
        (Some(uri), None) => {
            let (bytes, dependency) = source.external.read(uri, "image", index)?;
            source.dependencies.push(dependency);
            (Cow::Owned(bytes), mime)
        }
        (None, Some(view)) => {
            let mime = mime.context("glTF buffer-view image requires a MIME type")?;
            let view = &root.buffer_views[view.value()];
            let start = view.byte_offset.map_or(0, |offset| offset.0 as usize);
            let end = start + view.byte_length.0 as usize;
            let bytes = &source.buffers[view.buffer.value()][start..end];
            (Cow::Borrowed(bytes), Some(mime))
        }
        _ => bail!("glTF image requires exactly one URI or buffer view"),
    };
    *remaining_source_bytes = remaining_source_bytes
        .checked_sub(bytes.len())
        .context("total glTF image source bytes exceed the size limit")?;
    let format = match bytes.as_ref() {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => ImageFormat::Png,
        [0xff, 0xd8, 0xff, ..] => ImageFormat::Jpeg,
        _ => bail!("glTF image is missing a PNG or JPEG signature"),
    };
    if let Some(mime) = mime {
        ensure!(
            format == mime_format(mime)?,
            "glTF image bytes do not match its MIME type"
        );
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_TEXTURE_DIMENSION);
    limits.max_image_height = Some(MAX_TEXTURE_DIMENSION);
    limits.max_alloc = Some(2 * MAX_FILE_BYTES as u64);
    let file = Cursor::new(bytes.as_ref());
    match format {
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(file, limits.clone())
                .context("read glTF PNG header or dimensions")?;
            decode_pixels(decoder, limits, texture_budget)
        }
        ImageFormat::Jpeg => {
            let decoder = JpegDecoder::new(file).context("read glTF JPEG header")?;
            decode_pixels(decoder, limits, texture_budget)
        }
        _ => unreachable!(),
    }
}

fn decode_pixels(
    mut decoder: impl ImageDecoder,
    mut limits: Limits,
    texture_budget: usize,
) -> Result<RgbaImage> {
    let (width, height) = decoder.dimensions();
    limits
        .check_dimensions(width, height)
        .context("glTF image dimensions exceed the texture limit")?;
    rgba_ktx::check_size(width, height, texture_budget)?;
    limits
        .reserve(decoder.total_bytes())
        .context("glTF image pixels exceed the decode budget")?;
    decoder.set_limits(limits)?;
    let pixels = DynamicImage::from_decoder(decoder).context("decode glTF image pixels")?;
    Ok(pixels.into_rgba8())
}

fn mime_format(mime: &str) -> Result<ImageFormat> {
    match mime {
        "image/png" => Ok(ImageFormat::Png),
        "image/jpeg" => Ok(ImageFormat::Jpeg),
        _ => bail!("unsupported glTF image MIME type {mime:?}, expected image/png or image/jpeg"),
    }
}
