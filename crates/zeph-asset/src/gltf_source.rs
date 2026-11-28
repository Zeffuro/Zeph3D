use std::{
    fmt,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

pub const MAX_BUFFERS: usize = 1023;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum GltfInput {
    Buffer(usize),
    Image(usize),
}

impl GltfInput {
    pub fn location(self) -> (&'static str, usize) {
        match self {
            Self::Buffer(index) => ("buffer", index),
            Self::Image(index) => ("image", index),
        }
    }

    pub fn from_suffix(value: &str) -> Option<Self> {
        let (kind, index) = value.split_once('-')?;
        if !index.bytes().all(|byte| byte.is_ascii_digit())
            || (index.len() > 1 && index.starts_with('0'))
        {
            return None;
        }
        let index = index.parse().ok()?;
        match kind {
            "buffer" => Some(Self::Buffer(index)),
            "image" => Some(Self::Image(index)),
            _ => None,
        }
    }
}

impl fmt::Display for GltfInput {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, index) = self.location();
        write!(out, "{kind}-{index}")
    }
}

pub fn relative_uri(uri: &str) -> Result<PathBuf> {
    ensure!(
        uri.match_indices('%').all(|(index, _)| {
            uri.as_bytes()
                .get(index + 1..index + 3)
                .is_some_and(|escape| escape.iter().all(u8::is_ascii_hexdigit))
        }),
        "Malformed percent escape in glTF URI"
    );
    let name = percent_encoding::percent_decode_str(uri)
        .decode_utf8()
        .context("non-UTF-8 glTF URI")?;
    let mut normalized = PathBuf::new();
    ensure!(
        !name.contains(['\\', ':', '#', '?', '\0']),
        "glTF URI must be a relative file inside the source directory"
    );
    for component in Path::new(name.as_ref()).components() {
        match component {
            Component::Normal(name) => normalized.push(name),
            Component::CurDir => (),
            _ => anyhow::bail!("glTF URI must be a relative file inside the source directory"),
        }
    }
    ensure!(!normalized.as_os_str().is_empty(), "Empty glTF file URI");
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_gltf_uris_normalize_and_reject_invalid_escapes() {
        assert_eq!(
            relative_uri("./textures/panel%20paint.png").unwrap(),
            Path::new("textures").join("panel paint.png")
        );
        for uri in [
            "",
            ".",
            "..",
            "%2e%2e/image.png",
            "/local.bin",
            "C%3A/local.bin",
            "https://example.com/image.png",
            "textures%5cimage.png",
            "image%0G.png",
            "image%.png",
            "image.bin%00",
            "image%FF.png",
            "image.png?kind=normal",
        ] {
            assert!(relative_uri(uri).is_err(), "{uri}");
        }
    }
}
