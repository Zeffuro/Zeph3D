use std::{
    cell::OnceCell,
    ffi::{OsStr, OsString},
    path::PathBuf,
};

use anyhow::{Context, Result, ensure};

use crate::mesh_texture::{Codec, Encoding};

#[derive(Clone, Copy, Default)]
enum Policy {
    Auto,
    Balanced,
    #[default]
    Lossless,
    All(Codec),
}

#[derive(Default)]
pub(crate) struct MeshTextures {
    policy: Policy,
    compiler: Option<OsString>,
    usable: OnceCell<bool>,
}

impl MeshTextures {
    pub fn new(mode: Option<OsString>, compiler: Option<OsString>) -> Result<Self> {
        let mode = mode
            .as_ref()
            .map(|name| name.to_str().context("texture encoding must be UTF-8"))
            .transpose()?;
        let policy = match mode {
            Some("auto") => Policy::Auto,
            Some("balanced") => Policy::Balanced,
            Some("rgba8") | None if compiler.is_none() => return Ok(Self::default()),
            Some("rgba8") => anyhow::bail!("--ktx requires a compressed texture policy"),
            Some(name) => Policy::All(name.parse()?),
            None => Policy::All(Codec::Uastc),
        };
        ensure!(
            compiler.as_ref().is_none_or(|p| !p.is_empty()),
            "empty KTX path"
        );
        let usable = OnceCell::new();
        if compiler.is_some() {
            let _ = usable.set(true);
        }
        Ok(Self {
            policy,
            compiler: compiler.or_else(find_compiler),
            usable,
        })
    }

    pub fn select(&self, (w, h): (u32, u32), srgb: bool, uses_alpha: bool) -> Encoding {
        let codec = match self.policy {
            Policy::Auto
                if srgb
                    && !uses_alpha
                    && w.is_multiple_of(4)
                    && h.is_multiple_of(4)
                    && u64::from(w) * u64::from(h) >= 256 * 256
                    && self
                        .compiler
                        .as_deref()
                        .is_some_and(|path| *self.usable.get_or_init(|| supports_uastc(path))) =>
            {
                Codec::Uastc
            }
            Policy::Balanced if srgb => Codec::Uastc,
            Policy::All(codec) => codec,
            _ => Codec::Rgba8,
        };
        Encoding {
            codec,
            ktx: self.compiler.clone(),
        }
    }
}

fn supports_uastc(path: &OsStr) -> bool {
    use std::{
        io::{Read, Seek},
        process::Stdio,
        time::Duration,
    };

    let probe = || -> Result<bool> {
        let mut output = tempfile::tempfile()?;
        let command = &mut crate::mesh_texture::encoder(path);
        command
            .arg("--help")
            .stderr(Stdio::null())
            .stdout(output.try_clone()?);
        crate::mesh_texture::run_encoder(command, Some(Duration::from_secs(3)))?;
        output.rewind()?;
        let mut help = String::new();
        output.take(65536).read_to_string(&mut help)?;
        Ok(help.contains("--uastc-quality") && help.contains("--codec"))
    };
    probe().unwrap_or(false)
}

pub(super) fn find_compiler() -> Option<OsString> {
    if let Some(path) = std::env::var_os("KTX").filter(|p| PathBuf::from(p).is_file()) {
        return Some(path);
    }
    let exe = format!("ktx{}", std::env::consts::EXE_SUFFIX);
    let local = std::env::current_exe().ok()?.parent()?.join("ktx/bin");
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::iter::once(local)
        .chain(std::env::split_paths(&path).filter(|p| p.is_absolute()))
        .map(|dir| dir.join(&exe))
        .find(|p| p.is_file())
        .map(PathBuf::into_os_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_protects_data_masks_small_images_and_unaligned_blocks() {
        let mut settings = MeshTextures {
            policy: Policy::Auto,
            compiler: None,
            usable: OnceCell::from(true),
        };
        let size = (256, 256);
        assert_eq!(settings.select(size, true, false).codec, Codec::Rgba8);
        settings.compiler = Some("ktx".into());
        assert_eq!(settings.select(size, true, false).codec, Codec::Uastc);
        assert_eq!(settings.select(size, true, true).codec, Codec::Rgba8);
        assert_eq!(settings.select(size, false, false).codec, Codec::Rgba8);
        assert_eq!(settings.select((128, 128), true, false).codec, Codec::Rgba8);
        assert_eq!(
            settings.select((1008, 981), true, false).codec,
            Codec::Rgba8
        );
    }
}
