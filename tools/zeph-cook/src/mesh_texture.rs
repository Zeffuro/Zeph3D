use std::{
    ffi::{OsStr, OsString},
    process::Command,
    str::FromStr,
};

use anyhow::{Context, Result, bail, ensure};
use zeph_asset::{Texture, TextureEncoding, read_file};

pub(super) fn encoder(path: &OsStr) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.arg("encode");
    command
}

pub(super) fn run_encoder(
    command: &mut Command,
    timeout: Option<std::time::Duration>,
) -> Result<()> {
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    let lease = std::env::var_os("ZEPH_COOK_LEASE").map(PathBuf::from);
    let active = || lease.as_ref().is_none_or(|path| path.is_file());
    ensure!(active(), "texture import cancelled");
    let start = Instant::now();
    let mut child = command.spawn()?;
    let result = (|| loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "KTX encoder failed with {status}");
            return Ok(());
        }
        ensure!(active(), "texture import cancelled");
        ensure!(
            timeout.is_none_or(|limit| start.elapsed() < limit),
            "KTX probe timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Codec {
    #[default]
    Rgba8,
    Uastc,
    Etc1s,
}

impl FromStr for Codec {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "rgba8" => Ok(Self::Rgba8),
            "uastc" => Ok(Self::Uastc),
            "etc1s" => Ok(Self::Etc1s),
            _ => bail!("unknown texture codec {value:?}, expected rgba8, uastc or etc1s"),
        }
    }
}

impl From<Codec> for TextureEncoding {
    fn from(codec: Codec) -> Self {
        match codec {
            Codec::Rgba8 => Self::Rgba8,
            Codec::Uastc => Self::Uastc,
            Codec::Etc1s => Self::Etc1s,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Encoding {
    pub codec: Codec,
    pub ktx: Option<OsString>,
}

impl Encoding {
    pub fn encode(
        &self,
        rgba_ktx: Vec<u8>,
        srgb: bool,
        (width, height): (u32, u32),
    ) -> Result<Vec<u8>> {
        let options: &[&str] = match self.codec {
            Codec::Rgba8 => return Ok(rgba_ktx),
            Codec::Uastc => &["uastc", "--uastc-quality", "2"],
            Codec::Etc1s => &["basis-lz", "--qlevel", "255", "--clevel", "2"],
        };
        let dimensions = [width, height];
        let levels = u32::BITS - width.max(height).leading_zeros();
        let scratch = tempfile::tempdir().context("create KTX encoder staging directory")?;
        let input = scratch.path().join("input.ktx2");
        let output = scratch.path().join("output.ktx2");
        std::fs::write(&input, &rgba_ktx).context("write glTF texture mip chain")?;
        drop(rgba_ktx);

        let compiler = self
            .ktx
            .clone()
            .or_else(crate::mesh_import::find_compiler)
            .context("KTX encoder unavailable (set KTX or use --ktx)")?;
        run_encoder(
            encoder(&compiler)
                .args(["--threads", "1", "--codec"])
                .args(options)
                .arg(input)
                .arg(&output),
            None,
        )
        .with_context(|| format!("run KTX encoder {compiler:?} (set KTX or use --ktx)"))?;
        let encoded =
            Texture::from_ktx2(read_file(&output)?).context("read encoded glTF texture")?;
        self.validate(&encoded, dimensions, levels, srgb)?;
        Ok(encoded.ktx2().to_vec())
    }

    fn validate(
        &self,
        encoded: &Texture,
        dimensions: [u32; 2],
        levels: u32,
        srgb: bool,
    ) -> Result<()> {
        ensure!(
            encoded.encoding() == TextureEncoding::from(self.codec),
            "KTX encoder returned {:?}, expected {:?}",
            encoded.encoding(),
            self.codec
        );
        ensure!(
            encoded.dimensions() == dimensions,
            "KTX encoder changed dimensions"
        );
        ensure!(
            encoded.mip_count() == levels,
            "KTX encoder changed mip count"
        );
        ensure!(
            encoded.srgb() == srgb,
            "KTX encoder changed transfer function"
        );
        encoded
            .transcode(false)
            .context("validate every encoded glTF texture mip")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::rgba_ktx;

    #[test]
    fn mesh_codecs_are_explicit_and_rgba8_needs_no_encoder() -> Result<()> {
        assert_eq!(Encoding::default().codec, Codec::Rgba8);
        assert_eq!("rgba8".parse::<Codec>()?, Codec::Rgba8);
        assert_eq!("uastc".parse::<Codec>()?, Codec::Uastc);
        assert_eq!("etc1s".parse::<Codec>()?, Codec::Etc1s);
        assert!("bc7".parse::<Codec>().is_err());
        let directory = tempfile::tempdir()?;
        let mut encoding = Encoding {
            codec: Codec::Rgba8,
            ktx: Some(directory.path().join("missing-ktx").into_os_string()),
        };
        let input = rgba_ktx::encode(&RgbaImage::new(7, 5), true);
        assert_eq!(encoding.encode(input.clone(), true, (7, 5))?, input);
        encoding.codec = Codec::Uastc;
        let error = encoding.encode(input, true, (7, 5)).unwrap_err();
        assert!(error.to_string().contains("missing-ktx"));
        Ok(())
    }

    #[test]
    fn rejects_wrong_codec_dimensions_mip_count_or_transfer() -> Result<()> {
        let bytes = rgba_ktx::encode(&RgbaImage::new(7, 5), true);
        let texture = Texture::from_ktx2(bytes)?;
        let mut encoding = Encoding::default();
        assert!(encoding.validate(&texture, [5, 7], 3, true).is_err());
        assert!(encoding.validate(&texture, [7, 5], 2, true).is_err());
        assert!(encoding.validate(&texture, [7, 5], 3, false).is_err());
        encoding.codec = Codec::Etc1s;
        assert!(encoding.validate(&texture, [7, 5], 3, true).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires Khronos ktx on PATH or in KTX"]
    fn ktx_preserves_supplied_mips_and_transfers() -> Result<()> {
        let pixels = RgbaImage::from_pixel(8, 4, Rgba([255, 0, 0, 48]));
        for codec in [Codec::Uastc, Codec::Etc1s] {
            let encoding = Encoding { codec, ktx: None };
            for srgb in [false, true] {
                let mut input = rgba_ktx::encode(&pixels, srgb);
                // A distinct 1×1 mip catches accidental regeneration from the red base.
                let index = 80 + 3 * 24;
                let tail = u64::from_le_bytes(input[index..index + 8].try_into()?) as usize;
                input[tail..tail + 4].copy_from_slice(&[0, 255, 0, 192]);
                let bytes = encoding.encode(input.clone(), srgb, pixels.dimensions())?;
                assert_eq!(encoding.encode(input, srgb, pixels.dimensions())?, bytes);
                let texture = Texture::from_ktx2(bytes)?;
                let fallback = texture.transcode(false)?;
                assert_eq!(fallback.srgb, srgb);
                assert_eq!(fallback.mips.len(), 4);
                let base = &fallback.mips[0][..4];
                let tail = &fallback.mips[3];
                assert!(base[0] > 220 && base[3].abs_diff(48) < 16, "{base:?}");
                assert!(tail[1] > 220 && tail[3].abs_diff(192) < 16, "{tail:?}");
                let compressed = texture.transcode(true)?;
                assert!(compressed.bc7);
                assert_eq!(compressed.mips.len(), 4);
            }
        }
        Ok(())
    }
}
