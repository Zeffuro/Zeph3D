use std::{ffi::OsStr, io::Cursor, path::Path};

use anyhow::{Context, Result, ensure};
use image::{
    GenericImage, ImageEncoder, ImageFormat, ImageReader, Rgba, RgbaImage, codecs::png::PngEncoder,
};
use zeph_asset::{AssetId, AssetKind, Texture, encode, read_file};
use zeph_text::ATLAS_SIZE;

pub fn cook(bitmap: &Path, id: &AssetId, ktx: Option<&OsStr>) -> Result<Vec<u8>> {
    let bytes = read_file(bitmap)?;
    let dimensions =
        ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png).into_dimensions()?;
    ensure!(dimensions == (128, 64), "expected a 128×64 bitmap font");
    let bitmap = image::load_from_memory_with_format(&bytes, ImageFormat::Png)?.to_rgba8();
    let [width, height] = ATLAS_SIZE;
    let mut atlas = RgbaImage::from_pixel(width, height, Rgba([255, 255, 255, 0]));
    atlas.copy_from(&bitmap, 0, 0)?;
    zeph_text::rasterize(|x, y, alpha| atlas.get_pixel_mut(x, y).0[3] = alpha)
        .map_err(|id| anyhow::anyhow!("glyph {id} exceeds its atlas cell"))?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(
        atlas.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )?;
    let texture = Texture::from_ktx2(super::texture::encode_png(&png, ktx, false)?)?;
    texture
        .transcode(false)
        .context("validate every UI font mip")?;
    encode(
        id,
        AssetKind::Texture,
        Texture::SCHEMA_VERSION,
        &[super::source_dependency(id, &png)?],
        texture.ktx2(),
    )
}
