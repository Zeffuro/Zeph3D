use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, OwnedTextureUpload, Renderer, TextureFormat, TextureHandle, TextureUpload,
};

use crate::offscreen::Offscreen;

pub(crate) trait Target {
    fn anti_aliasing(&self) -> AntiAliasing;
    fn supports_texture_format(&self, format: TextureFormat) -> bool;
    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>>;
    fn begin_texture_upload(&mut self, upload: OwnedTextureUpload) -> Result<()>;
    fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>>;
    fn unload_texture(&mut self, handle: TextureHandle) -> Result<()>;

    fn retire_texture(&mut self, handle: TextureHandle) -> Result<()> {
        self.unload_texture(handle)
    }
}

impl Target for Offscreen {
    fn anti_aliasing(&self) -> AntiAliasing {
        self.anti_aliasing()
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.supports_texture_format(format)
    }

    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        self.upload_textures(uploads)
    }

    fn begin_texture_upload(&mut self, upload: OwnedTextureUpload) -> Result<()> {
        self.begin_texture_upload(upload)
    }

    fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        self.poll_texture_upload()
    }

    fn unload_texture(&mut self, handle: TextureHandle) -> Result<()> {
        self.unload_texture(handle)
    }
}

impl Target for dyn Renderer + '_ {
    fn anti_aliasing(&self) -> AntiAliasing {
        Renderer::anti_aliasing(self)
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        Renderer::supports_texture_format(self, format)
    }

    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        Renderer::upload_textures(self, uploads)
    }

    fn begin_texture_upload(&mut self, upload: OwnedTextureUpload) -> Result<()> {
        Renderer::begin_texture_upload(self, upload)
    }

    fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        Renderer::poll_texture_upload(self)
    }

    fn unload_texture(&mut self, handle: TextureHandle) -> Result<()> {
        Renderer::unload_texture(self, handle)
    }

    fn retire_texture(&mut self, handle: TextureHandle) -> Result<()> {
        self.wait_for_texture_work()?;
        Renderer::unload_texture(self, handle)
    }
}
