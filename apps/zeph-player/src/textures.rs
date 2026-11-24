use std::time::Instant;

use anyhow::Result;
use zeph_render::{PreparedTextureBatch, TextureSource};
use zeph_rhi::{Renderer, TextureFormat, TextureHandle, TextureUpload};

use crate::offscreen::Offscreen;

pub(super) fn upload_offscreen(
    target: &mut Offscreen,
    sources: &[TextureSource<'_>],
    force_rgba8: bool,
) -> Result<Vec<TextureHandle>> {
    upload(
        target,
        sources,
        force_rgba8,
        Offscreen::supports_texture_format,
        Offscreen::upload_textures,
    )
}

pub(super) fn upload_window(
    target: &mut dyn Renderer,
    sources: &[TextureSource<'_>],
    force_rgba8: bool,
) -> Result<Vec<TextureHandle>> {
    upload(
        target,
        sources,
        force_rgba8,
        Renderer::supports_texture_format,
        Renderer::upload_textures,
    )
}

fn upload<T: ?Sized>(
    target: &mut T,
    sources: &[TextureSource<'_>],
    force_rgba8: bool,
    supports_format: impl Fn(&T, TextureFormat) -> bool,
    upload_textures: impl FnOnce(&mut T, &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>>,
) -> Result<Vec<TextureHandle>> {
    let started = Instant::now();
    let prepared = PreparedTextureBatch::new(sources, force_rgba8, |format| {
        supports_format(target, format)
    })?;
    let uploads = prepared.uploads();
    let prepare_us = started.elapsed().as_micros();
    let started = Instant::now();
    let handles = upload_textures(target, &uploads)?;
    let upload_us = started.elapsed().as_micros();
    for (source, upload) in sources.iter().zip(&uploads) {
        if let TextureSource::Cooked(id, _) = source {
            println!(
                "Texture {id} uploaded as {:?} ({} mip levels)",
                upload.format,
                upload.mips.len()
            );
        }
    }
    println!(
        "Texture batch uploaded ({} textures, prepare {prepare_us} us, upload call {upload_us} us)",
        uploads.len()
    );
    Ok(handles)
}
