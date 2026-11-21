use anyhow::Result;
use zeph_asset::{Texture, TexturePixels};
use zeph_rhi::{Extent, TextureFormat, TextureHandle, TextureUpload};

use crate::offscreen::Offscreen;

pub(super) struct PreparedTexture {
    pixels: TexturePixels,
    format: TextureFormat,
}

impl PreparedTexture {
    pub fn new(
        texture: &Texture,
        force_rgba8: bool,
        supports: impl FnOnce(TextureFormat) -> bool,
    ) -> Result<Self> {
        zeph_profile::scope!("Prepare cooked texture");
        let bc7 = if texture.srgb() {
            TextureFormat::Bc7Srgb
        } else {
            TextureFormat::Bc7Unorm
        };
        let pixels = texture.transcode(!force_rgba8 && supports(bc7))?;
        let format = match (pixels.bc7, pixels.srgb) {
            (true, _) => bc7,
            (false, true) => TextureFormat::Rgba8Srgb,
            (false, false) => TextureFormat::Rgba8Unorm,
        };
        Ok(Self { pixels, format })
    }

    pub fn upload(&self) -> TextureUpload<'_> {
        TextureUpload {
            extent: Extent {
                width: self.pixels.width,
                height: self.pixels.height,
            },
            format: self.format,
            mips: &self.pixels.mips,
        }
    }
}

pub(super) fn upload_offscreen(
    target: &mut Offscreen,
    texture: &Texture,
    force_rgba8: bool,
) -> Result<TextureHandle> {
    let prepared = PreparedTexture::new(texture, force_rgba8, |format| {
        target.supports_texture_format(format)
    })?;
    target.upload_texture(prepared.upload())
}
