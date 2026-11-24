use std::{ffi::OsStr, path::Path, process::Command};

use anyhow::{Context, Result, bail, ensure};
use zeph_asset::{AssetId, AssetKind, MAX_TEXTURE_DIMENSION, Texture, encode, read_file};

pub fn cook(path: &Path, id: &AssetId, ktx: Option<&OsStr>, linear: bool) -> Result<Vec<u8>> {
    let bytes = read_file(path)?;
    let dependency = crate::source_dependency(id, &bytes)?;
    let extension = path.extension().and_then(OsStr::to_str).unwrap_or_default();
    let data = if extension.eq_ignore_ascii_case("png") {
        encode_png(&bytes, ktx, linear)?
    } else if extension.eq_ignore_ascii_case("ktx2") {
        ensure!(
            ktx.is_none() && !linear,
            "--ktx and --linear apply to PNG input"
        );
        bytes
    } else {
        bail!("texture source must be PNG or KTX2");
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
