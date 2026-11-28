use std::{ffi::OsStr, path::Path, process::Command};

use anyhow::{Context, Result, bail, ensure};
use image::ImageFormat;
use zeph_asset::{
    AssetId, AssetKind, MAX_FILE_BYTES, MAX_TEXTURE_DIMENSION, Texture, encode, read_file,
};

use crate::{image_source, rgba_ktx};

pub fn cook(path: &Path, id: &AssetId, ktx: Option<&OsStr>, linear: bool) -> Result<Vec<u8>> {
    let bytes = read_file(path)?;
    let dependency = crate::source_dependency(id, &bytes)?;
    let extension = path.extension().and_then(OsStr::to_str).unwrap_or_default();
    let data = if extension.eq_ignore_ascii_case("png") {
        let configured_ktx = std::env::var_os("KTX");
        if let Some(compiler) = ktx.or(configured_ktx.as_deref()) {
            encode_png(&bytes, Some(compiler), linear)?
        } else {
            encode_rgba(&bytes, ImageFormat::Png, linear)?
        }
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        ensure!(ktx.is_none(), "--ktx requires PNG input");
        encode_rgba(&bytes, ImageFormat::Jpeg, linear)?
    } else if extension.eq_ignore_ascii_case("ktx2") {
        ensure!(
            ktx.is_none() && !linear,
            "--ktx requires PNG input and --linear requires PNG or JPEG input"
        );
        bytes
    } else {
        bail!("texture source must be PNG, JPEG, or KTX2");
    };
    let texture = Texture::from_ktx2(data)?;
    texture
        .transcode(false)
        .context("validate every texture mip before cooking")?;
    encode(
        id,
        AssetKind::Texture,
        Texture::SCHEMA_VERSION,
        &[dependency],
        texture.ktx2(),
    )
}

fn encode_rgba(bytes: &[u8], format: ImageFormat, linear: bool) -> Result<Vec<u8>> {
    ensure!(
        image_source::format(bytes) == Some(format),
        "texture signature does not match its {format:?} extension"
    );
    // The pixel decoders may finish before reading the end marker.
    let end: &[u8] = match format {
        ImageFormat::Png => b"\0\0\0\0IEND\xae\x42\x60\x82",
        ImageFormat::Jpeg => b"\xff\xd9",
        _ => unreachable!(),
    };
    ensure!(bytes.ends_with(end), "missing {format:?} end marker");
    let pixels = image_source::decode(bytes, format, MAX_FILE_BYTES, "texture")?;
    Ok(rgba_ktx::encode(&pixels, !linear))
}

pub(super) fn encode_png(bytes: &[u8], ktx: Option<&OsStr>, linear: bool) -> Result<Vec<u8>> {
    ensure!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"),
        "invalid PNG signature or header"
    );
    for start in [16, 20] {
        let value = bytes
            .get(start..start + 4)
            .context("truncated PNG dimensions")?;
        let dimension = u32::from_be_bytes(value.try_into()?);
        ensure!(
            (1..=MAX_TEXTURE_DIMENSION).contains(&dimension),
            "PNG dimensions exceed the texture limit"
        );
    }
    let compiler = ktx
        .map(OsStr::to_os_string)
        .or_else(|| std::env::var_os("KTX"))
        .unwrap_or_else(|| "ktx".into());
    let scratch = tempfile::tempdir().context("create KTX encoder staging directory")?;
    let input = scratch.path().join("input.png");
    let output = scratch.path().join("output.ktx2");
    std::fs::write(&input, bytes)?;
    let format = if linear {
        "R8G8B8A8_UNORM"
    } else {
        "R8G8B8A8_SRGB"
    };
    let transfer = if linear { "linear" } else { "srgb" };
    let status = Command::new(&compiler)
        .args([
            "create",
            "--format",
            format,
            "--assign-tf",
            transfer,
            "--generate-mipmap",
            "--encode",
            "uastc",
            "--threads",
            "1",
        ])
        .arg(&input)
        .arg(&output)
        .status()
        .with_context(|| format!("launch KTX encoder {compiler:?} (set KTX or use --ktx)"))?;
    ensure!(status.success(), "KTX encoder failed with {status}");
    read_file(&output)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{
        ExtendedColorType, ImageEncoder,
        codecs::{jpeg::JpegEncoder, png::PngEncoder},
    };
    use zeph_asset::{Asset, DependencyKind, content_hash};

    use super::*;

    fn png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes).write_image(rgba, width, height, ExtendedColorType::Rgba8)?;
        Ok(bytes)
    }

    fn jpeg() -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut bytes, 100).encode(
            &[112, 124, 145].repeat(6),
            3,
            2,
            ExtendedColorType::Rgb8,
        )?;
        Ok(bytes)
    }

    #[test]
    fn png_texture_filters_rgb_in_the_selected_transfer_and_keeps_alpha_linear() -> Result<()> {
        let base = [0; 12].into_iter().chain([255; 12]).collect::<Vec<u8>>();
        let bytes = png(3, 2, &base)?;
        for (linear, tail) in [(false, [188, 188, 188, 128]), (true, [128; 4])] {
            let ktx = encode_rgba(&bytes, ImageFormat::Png, linear)?;
            assert_eq!(ktx, encode_rgba(&bytes, ImageFormat::Png, linear)?);
            let pixels = Texture::from_ktx2(ktx)?.transcode(false)?;
            assert_eq!([pixels.width, pixels.height], [3, 2]);
            assert_eq!(pixels.srgb, !linear);
            assert!(!pixels.bc7);
            assert_eq!(pixels.mips, [base.clone(), tail.to_vec()]);
        }
        Ok(())
    }

    #[test]
    fn jpeg_texture_cooks_opaque_linear_mips_and_ktx2_passes_through() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let id = AssetId::parse("texture/fixture")?;
        let source = directory.path().join("fixture.JPEG");
        let bytes = jpeg()?;
        fs::write(&source, &bytes)?;

        let cooked = cook(&source, &id, None, true)?;
        let asset = Asset::decode(&cooked)?;
        assert_eq!(asset.id, id);
        assert_eq!(asset.dependencies.len(), 1);
        assert_eq!(asset.dependencies[0].kind, DependencyKind::Source);
        assert_eq!(asset.dependencies[0].hash, content_hash(&bytes));
        let pixels = Texture::decode(&asset)?.transcode(false)?;
        assert_eq!([pixels.width, pixels.height], [3, 2]);
        assert!(!pixels.srgb);
        assert_eq!(
            pixels.mips.iter().map(Vec::len).collect::<Vec<_>>(),
            [24, 4]
        );
        for mip in &pixels.mips {
            for pixel in mip.as_chunks::<4>().0 {
                assert_eq!(pixel[3], 255);
                for (&actual, expected) in pixel.iter().zip([112, 124, 145]) {
                    assert!(actual.abs_diff(expected) <= 2);
                }
            }
        }

        assert!(cook(&source, &id, Some(OsStr::new("ktx")), false).is_err());
        let source = directory.path().join("fixture.ktx2");
        fs::write(&source, asset.payload)?;
        let passthrough = cook(&source, &id, None, false)?;
        assert_eq!(Asset::decode(&passthrough)?.payload, asset.payload);
        assert!(cook(&source, &id, None, true).is_err());
        Ok(())
    }

    #[test]
    fn texture_rejects_mislabelled_truncated_and_oversized_sources() -> Result<()> {
        let png_bytes = png(1, 1, &[80, 120, 180, 255])?;
        let jpeg_bytes = jpeg()?;
        for (bytes, format, marker_len) in [
            (&png_bytes, ImageFormat::Png, 12),
            (&jpeg_bytes, ImageFormat::Jpeg, 2),
        ] {
            assert!(
                encode_rgba(&bytes[..bytes.len() - marker_len], format, false)
                    .unwrap_err()
                    .to_string()
                    .contains("end marker")
            );
        }
        assert!(
            encode_rgba(&png_bytes, ImageFormat::Jpeg, false)
                .unwrap_err()
                .to_string()
                .contains("does not match")
        );
        let width = MAX_TEXTURE_DIMENSION + 1;
        let oversized = png(width, 1, &vec![0; width as usize * 4])?;
        assert!(
            encode_rgba(&oversized, ImageFormat::Png, false)
                .unwrap_err()
                .to_string()
                .contains("header or dimensions")
        );
        assert!(
            rgba_ktx::check_size(MAX_TEXTURE_DIMENSION, MAX_TEXTURE_DIMENSION, MAX_FILE_BYTES)
                .unwrap_err()
                .to_string()
                .contains("mip chain")
        );
        Ok(())
    }
}
