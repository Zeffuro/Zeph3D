use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use eframe::egui::ColorImage;
use zeph_asset::{Asset, ContentHash, Texture, read_file};

use super::jobs::{JobProgress, check_regular, project_root};

const SIDE: u32 = 96;

pub(super) struct Thumbnail {
    pub path: PathBuf,
    pub hash: ContentHash,
    pub image: ColorImage,
}

pub(super) fn load(
    root: &Path,
    path: PathBuf,
    hash: ContentHash,
    progress: &JobProgress,
) -> Result<Thumbnail> {
    let absolute = project_root(root)?.join(&path);
    check_regular(&absolute)?;
    let bytes = read_file(&absolute)?;
    let asset = Asset::decode(&bytes)?;
    ensure!(asset.hash == hash, "Texture changed. Refresh the browser.");
    let texture = Texture::decode(&asset)?;
    progress.check()?;
    let pixels = texture.transcode(false)?;
    progress.check()?;
    let [width, height] = texture.dimensions();
    let side = width.max(height);
    let level = (0..pixels.mips.len())
        .take_while(|level| (side >> level) >= SIDE)
        .last()
        .unwrap_or(0);
    let source_width = (width >> level).max(1) as usize;
    let source_height = (height >> level).max(1) as usize;
    let width = ((width * SIDE / side).max(1).min(width)) as usize;
    let height = ((height * SIDE / side).max(1).min(height)) as usize;
    let mip = pixels.mips.get(level).context("Texture has no mip data")?;
    let mut image = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let offset =
                ((y * source_height / height) * source_width + x * source_width / width) * 4;
            image.extend_from_slice(&mip[offset..offset + 4]);
        }
    }
    Ok(Thumbnail {
        path,
        hash,
        image: ColorImage::from_rgba_unmultiplied([width, height], &image),
    })
}
