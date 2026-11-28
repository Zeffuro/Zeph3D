use std::path::Path;

use anyhow::{Context, Result};
use image::{Rgba, RgbaImage};
use zeph_asset::{AssetId, FontAsset, Texture};
use zeph_text::Typeface;

pub fn cook(path: &Path, id: &AssetId) -> Result<Vec<u8>> {
    let bytes = FontAsset::read_source(path)?;
    let typeface = Typeface::from_bytes(bytes.clone()).context("read project font")?;
    let [width, height] = typeface.dimensions();
    let mut atlas = RgbaImage::from_pixel(width, height, Rgba([255, 255, 255, 0]));
    typeface.rasterize(|x, y, alpha| atlas.get_pixel_mut(x, y).0[3] = alpha);
    let texture = Texture::from_ktx2(super::rgba_ktx::encode(&atlas, false))?;
    FontAsset::encode(
        id,
        &[super::source_dependency(id, &bytes)?],
        &bytes,
        texture.ktx2(),
    )
}
