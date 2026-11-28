use std::borrow::Cow;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, RgbaImage};
use zeph_asset::gltf_source::GltfInput;

use crate::{gltf_source::SourceDocument, image_source};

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
            let (bytes, dependency) = source.external.read(uri, GltfInput::Image(index))?;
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
    let format =
        image_source::format(&bytes).context("glTF image is missing a PNG or JPEG signature")?;
    if let Some(mime) = mime {
        ensure!(
            format == mime_format(mime)?,
            "glTF image bytes do not match its MIME type"
        );
    }
    image_source::decode(&bytes, format, texture_budget, "glTF")
}

fn mime_format(mime: &str) -> Result<ImageFormat> {
    match mime {
        "image/png" => Ok(ImageFormat::Png),
        "image/jpeg" => Ok(ImageFormat::Jpeg),
        _ => bail!("unsupported glTF image MIME type {mime:?}, expected image/png or image/jpeg"),
    }
}
