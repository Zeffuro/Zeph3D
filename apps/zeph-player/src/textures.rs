use std::{fmt, ops::RangeInclusive, time::Instant};

use anyhow::Context;
use anyhow::{Result, ensure};
use zeph_asset::AssetId;
use zeph_render::{Project, TextureSource};
mod blocks;

pub(super) fn compact(project: &Project) -> std::collections::HashMap<AssetId, TextureFormat> {
    if std::env::var("ZEPH_TEXTURE_BLOCKS").as_deref() == Ok("1") {
        project.compact_mesh_formats()
    } else {
        Default::default()
    }
}
use zeph_rhi::{Renderer, TextureFormat, TextureHandle, TextureUpload};

use crate::offscreen::Offscreen;

pub(super) mod residency;

#[derive(Debug)]
pub(super) struct TextureBudgetExceeded {
    pub needed: u64,
    pub remaining: u64,
}

impl fmt::Display for TextureBudgetExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "texture mip payload needs {} bytes with {} available",
            self.needed, self.remaining
        )
    }
}

impl std::error::Error for TextureBudgetExceeded {}

pub(super) fn upload_offscreen(
    target: &mut Offscreen,
    sources: &[TextureSource<'_>],
    force_rgba8: bool,
    formats: &std::collections::HashMap<AssetId, TextureFormat>,
) -> Result<Vec<TextureHandle>> {
    Ok(upload(
        target,
        sources,
        force_rgba8,
        Offscreen::supports_texture_format,
        Offscreen::upload_textures,
        |id| (0, formats.get(id).copied()),
        0..=u64::MAX,
    )?
    .0)
}

pub(super) fn upload_window(
    target: &mut dyn Renderer,
    sources: &[TextureSource<'_>],
    force_rgba8: bool,
    formats: &std::collections::HashMap<AssetId, TextureFormat>,
) -> Result<Vec<TextureHandle>> {
    Ok(upload(
        target,
        sources,
        force_rgba8,
        Renderer::supports_texture_format,
        Renderer::upload_textures,
        |id| (0, formats.get(id).copied()),
        0..=u64::MAX,
    )?
    .0)
}

fn upload<T: ?Sized>(
    target: &mut T,
    sources: &[TextureSource<'_>],
    force_rgba8: bool,
    supports_format: impl Fn(&T, TextureFormat) -> bool,
    upload_textures: impl FnOnce(&mut T, &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>>,
    selection: impl Fn(&AssetId) -> (u32, Option<TextureFormat>),
    allowed_bytes: RangeInclusive<u64>,
) -> Result<(Vec<TextureHandle>, u64)> {
    let started = Instant::now();
    let prepared = sources
        .iter()
        .map(|source| {
            let TextureSource::Cooked(id, texture) = source else {
                return Ok(None);
            };
            let (first, preferred) = selection(id);
            let (format, bytes) =
                blocks::layout(texture, first, preferred, force_rgba8, |format| {
                    supports_format(target, format)
                })
                .with_context(|| format!("invalid texture mip {first} for {id}"))?;
            blocks::prepare(texture, first, format, bytes)
                .map(Some)
                .with_context(|| format!("prepare cooked texture {id}"))
        })
        .collect::<Result<Vec<_>>>()?;
    let uploads: Vec<_> = sources
        .iter()
        .zip(&prepared)
        .map(|(source, cooked)| match source {
            TextureSource::Cooked(..) => cooked.as_ref().unwrap().as_upload(),
            TextureSource::White => TextureSource::white_upload(),
            TextureSource::Environment(map) => TextureSource::environment_upload(map),
            TextureSource::Generated(upload) => *upload,
        })
        .collect();
    let pixels: Vec<_> = uploads
        .iter()
        .map(|upload| upload.mips.iter().map(|mip| mip.len() as u64).sum::<u64>())
        .collect();
    let mip_bytes = pixels.iter().sum::<u64>();
    if mip_bytes > *allowed_bytes.end() {
        return Err(TextureBudgetExceeded {
            needed: mip_bytes,
            remaining: *allowed_bytes.end(),
        }
        .into());
    }
    ensure!(
        mip_bytes >= *allowed_bytes.start(),
        "texture mip payload is smaller than its reserved size"
    );
    let prepare_us = started.elapsed().as_micros();
    let started = Instant::now();
    let handles = upload_textures(target, &uploads)?;
    let upload_us = started.elapsed().as_micros();
    let mut base_mip_bytes = 0u64;
    for ((source, upload), bytes) in sources.iter().zip(&uploads).zip(pixels) {
        base_mip_bytes += upload.mips[0].len() as u64;
        if let TextureSource::Cooked(id, _) = source {
            println!(
                "Texture {id} uploaded as {:?} ({} mip levels), {bytes} payload bytes",
                upload.format,
                upload.mips.len()
            );
        }
    }
    println!(
        "Texture batch uploaded ({} textures, prepare {prepare_us} us, upload call {upload_us} us), {mip_bytes} payload bytes ({base_mip_bytes} base mip bytes)",
        uploads.len()
    );
    Ok((handles, mip_bytes))
}
