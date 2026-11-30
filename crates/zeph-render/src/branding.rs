use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::Project;

const MAX_PNG_BYTES: usize = 4 * 1024 * 1024;
const MAX_ICON_SIZE: u32 = 1024;

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectBranding {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl ProjectBranding {
    pub fn is_empty(&self) -> bool {
        self.window_title.is_none() && self.icon.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(title) = &self.window_title {
            ensure!(
                !title.trim().is_empty()
                    && title.chars().count() <= 160
                    && !title.chars().any(char::is_control),
                "Window title must contain 1 to 160 characters without control characters"
            );
        }
        if let Some(icon) = &self.icon {
            let valid_component = |part: &str| {
                !part.is_empty()
                    && !part.starts_with('.')
                    && part.trim() == part
                    && !part.ends_with('.')
                    && !part
                        .chars()
                        .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
            };
            ensure!(
                icon.len() <= 240
                    && icon.starts_with("assets/")
                    && icon.split('/').all(valid_component)
                    && Path::new(icon)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
                "Project icon must be a project-relative PNG path under assets/, using forward slashes"
            );
        }
        Ok(())
    }

    pub fn read_icon(&self, project_root: &Path) -> Result<Option<BrandingIcon>> {
        self.validate()?;
        let Some(icon) = &self.icon else {
            return Ok(None);
        };
        let result = || -> Result<_> {
            let expected = project_root.canonicalize()?.join(icon);
            ensure!(
                expected.canonicalize()? == expected,
                "icon path must resolve to the same project file"
            );
            ensure!(expected.is_file(), "icon must be a regular file");
            let mut bytes = Vec::new();
            File::open(expected)?
                .take(MAX_PNG_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= MAX_PNG_BYTES, "icon exceeds 4 MiB");
            let (rgba, size) = decode(&bytes)?;
            Ok(BrandingIcon {
                png: bytes,
                rgba,
                size,
            })
        };
        result()
            .map(Some)
            .with_context(|| format!("Read project icon {icon:?}"))
    }
}

pub struct BrandingIcon {
    pub png: Vec<u8>,
    pub rgba: Vec<u8>,
    pub size: u32,
}

impl Project {
    pub fn branding(&self) -> &ProjectBranding {
        &self.branding
    }
}

pub fn default_branding_icon() -> (Vec<u8>, u32) {
    const ICO: &[u8] = include_bytes!("../../../apps/zeph-editor/windows/editor.ico");
    let entries = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
    let entry = ICO[6..6 + entries * 16]
        .as_chunks::<16>()
        .0
        .iter()
        .find(|entry| entry[0] == 32 && entry[1] == 32)
        .expect("Zeph3D icon includes a 32-pixel image");
    let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
    let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
    decode(&ICO[offset..offset + len]).expect("valid built-in Zeph3D icon")
}

fn decode(bytes: &[u8]) -> Result<(Vec<u8>, u32)> {
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: 16 * 1024 * 1024,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let size = info.width;
    ensure!(
        size == info.height && (1..=MAX_ICON_SIZE).contains(&size),
        "icon must be square and at most {MAX_ICON_SIZE} pixels per side"
    );
    ensure!(
        info.animation_control.is_none(),
        "icon must be a non-animated PNG"
    );
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .context("icon dimensions exceed PNG limits")?
    ];
    let output = reader.next_frame(&mut pixels)?;
    reader.finish()?;
    pixels.truncate(output.buffer_size());
    use png::ColorType::{Grayscale, GrayscaleAlpha, Indexed, Rgb, Rgba};
    let rgba = match output.color_type {
        Rgba => pixels,
        Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        Grayscale => pixels.into_iter().flat_map(|v| [v, v, v, 255]).collect(),
        Indexed => anyhow::bail!("icon palette could not be expanded"),
    };
    Ok((rgba, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::{EditCommand, EditSession};

    #[test]
    fn branding_accepts_unicode_and_round_trips_through_undo_and_manifest() -> Result<()> {
        let manifest = br#"{"version":1,"title":"Fixture","default_scene":"entry","scenes":[
            {"id":"entry","title":"Entrance","background":[0,0,0],"geometry":{"type":"entities","entities":[]}}]}"#;
        let mut session = EditSession::read_manifest(manifest.as_slice())?;
        let branding = ProjectBranding {
            window_title: Some("Ångström 猫".to_owned()),
            icon: Some("assets/branding/game icon.png".to_owned()),
        };
        assert!(
            !session
                .manifest_json()?
                .windows(10)
                .any(|bytes| bytes == b"\"branding\"")
        );
        session.execute(EditCommand::SetProjectBranding {
            branding: branding.clone(),
        })?;
        assert_eq!(
            Project::read_manifest(session.manifest_json()?.as_slice())?.branding(),
            &branding
        );
        session.execute(EditCommand::Undo {})?;
        assert!(session.project().branding().is_empty());
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.project().branding(), &branding);
        Ok(())
    }

    #[test]
    fn branding_icon_requires_an_ordinary_project_png_and_decodes_rgba() -> Result<()> {
        let folder = tempfile::tempdir()?;
        std::fs::create_dir(folder.path().join("assets"))?;
        let icon = folder.path().join("assets/icon.png");
        let branding = ProjectBranding {
            icon: Some("assets/icon.png".to_owned()),
            ..Default::default()
        };
        assert!(branding.read_icon(folder.path()).is_err());
        std::fs::write(&icon, b"not an icon")?;
        assert!(branding.read_icon(folder.path()).is_err());
        let png = |width, height| -> Result<Vec<u8>> {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::GrayscaleAlpha);
            encoder
                .write_header()?
                .write_image_data(&[60, 0, 180, 255][..(width * height * 2) as usize])?;
            Ok(bytes)
        };
        std::fs::write(&icon, png(1, 2)?)?;
        assert!(branding.read_icon(folder.path()).is_err());
        let bytes = png(1, 1)?;
        std::fs::write(&icon, &bytes)?;
        let loaded = branding.read_icon(folder.path())?.context("missing icon")?;
        assert_eq!(
            (loaded.size, loaded.rgba.as_slice()),
            (1, [60, 60, 60, 0].as_slice())
        );
        assert_eq!(loaded.png, bytes);
        for path in [
            "../icon.png",
            "assets/../icon.png",
            "assets/.hidden/icon.png",
            "C:/icon.png",
            "assets/icon.jpg",
        ] {
            assert!(
                ProjectBranding {
                    icon: Some(path.to_owned()),
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        let (pixels, size) = default_branding_icon();
        assert_eq!((size, pixels.len()), (32, 32 * 32 * 4));
        Ok(())
    }
}
