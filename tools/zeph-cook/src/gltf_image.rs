use std::borrow::Cow;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageDecoder, ImageFormat};
use zeph_asset::{ContentHash, content_hash, gltf_source::GltfInput};

use crate::{gltf_source::SourceDocument, image_source};

#[derive(Debug)]
pub struct ImageInput<'a> {
    bytes: Cow<'a, [u8]>,
    format: ImageFormat,
    hash: Option<ContentHash>,
}

impl ImageInput<'_> {
    pub fn fingerprint(&self) -> ContentHash {
        self.hash.unwrap_or_else(|| content_hash(&self.bytes))
    }

    pub fn decoder(&self, texture_budget: usize) -> Result<Box<dyn ImageDecoder + '_>> {
        image_source::decoder(&self.bytes, self.format, texture_budget, "glTF")
    }
}

pub fn read<'a>(
    source: &'a mut SourceDocument,
    index: usize,
    remaining_source_bytes: &mut usize,
) -> Result<ImageInput<'a>> {
    let root = source.model.as_json();
    let image = root.images.get(index).context("unknown glTF image")?;
    let mime = image.mime_type.as_ref().map(|mime| mime.0.as_str());
    let (bytes, mime, hash) = match (&image.uri, image.buffer_view) {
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
            (Cow::Owned(bytes), Some(embedded_mime), None)
        }
        (Some(uri), None) => {
            let (bytes, dependency) = source.external.read(uri, GltfInput::Image(index))?;
            let hash = dependency.hash;
            source.dependencies.push(dependency);
            (Cow::Owned(bytes), mime, Some(hash))
        }
        (None, Some(view)) => {
            let mime = mime.context("glTF buffer-view image requires a MIME type")?;
            let view = &root.buffer_views[view.value()];
            let start = view.byte_offset.map_or(0, |offset| offset.0 as usize);
            let end = start + view.byte_length.0 as usize;
            let bytes = &source.buffers[view.buffer.value()][start..end];
            (Cow::Borrowed(bytes), Some(mime), None)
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
    Ok(ImageInput {
        bytes,
        format,
        hash,
    })
}

fn mime_format(mime: &str) -> Result<ImageFormat> {
    match mime {
        "image/png" => Ok(ImageFormat::Png),
        "image/jpeg" => Ok(ImageFormat::Jpeg),
        _ => bail!("unsupported glTF image MIME type {mime:?}, expected image/png or image/jpeg"),
    }
}
