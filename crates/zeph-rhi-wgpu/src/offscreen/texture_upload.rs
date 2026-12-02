use anyhow::Result;
use zeph_rhi::{OwnedTextureUpload, TextureHandle};

use super::WgpuOffscreen;

impl WgpuOffscreen {
    pub fn begin_texture_upload(&mut self, upload: OwnedTextureUpload) -> Result<()> {
        self.texture_uploads.begin(&self.render, upload)
    }

    pub fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        self.texture_uploads.poll(&mut self.render)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    use anyhow::ensure;
    use zeph_rhi::{AlphaMode, Draw, DrawTexture, Extent, Frame, TextureFormat, Vertex};

    use super::*;

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn native_queued_texture_upload_preserves_the_old_binding() -> Result<()> {
        let _gpu = crate::NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let patch = Extent {
            width: 1,
            height: 1,
        };
        let canvas = Extent {
            width: 4,
            height: 4,
        };
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let upload = |color: [u8; 4]| OwnedTextureUpload {
            extent: patch,
            format: TextureFormat::Rgba8Srgb,
            mips: vec![color.to_vec()],
        };
        let mut target = WgpuOffscreen::new(canvas, true)?;
        let old = target.upload_texture(upload(red).as_upload())?;
        let vertices = [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]].map(|[x, y]| Vertex {
            clip_position: [x, y, 0.5, 1.0],
            color: [1.0; 4],
            uv: [0.5; 2],
            ..Default::default()
        });
        let draw = |target: &mut WgpuOffscreen, handle| {
            target.draw_rgba8(Frame {
                clear: [0.0; 4],
                vertices: &vertices,
                material_details: &[],
                material_uvs: &[],
                draws: &[Draw {
                    first_vertex: 0,
                    vertex_count: 3,
                    alpha: AlphaMode::Opaque,
                    texture: Some(DrawTexture::Sprite(handle)),
                }],
                lighting: None,
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: None,
            })
        };
        assert!(target.poll_texture_upload()?.is_none());
        target.texture_uploads.discard(&target.render)?;
        target.begin_texture_upload(upload(green))?;
        target.texture_uploads.discard(&target.render)?;
        assert!(target.poll_texture_upload()?.is_none());
        target.begin_texture_upload(upload(green))?;
        assert!(target.begin_texture_upload(upload(green)).is_err());
        assert_eq!(draw(&mut target, old)?, red.repeat(16));

        let start = Instant::now();
        let next = loop {
            if let Some(handle) = target.poll_texture_upload()? {
                break handle;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "queued upload timed out"
            );
            thread::sleep(Duration::from_millis(1));
        };
        assert_ne!(old, next);
        assert!(target.poll_texture_upload()?.is_none());
        assert_eq!(draw(&mut target, next)?, green.repeat(16));
        assert_eq!(draw(&mut target, old)?, red.repeat(16));
        target.unload_texture(old)?;
        assert!(draw(&mut target, old).is_err());
        target.unload_texture(next)
    }
}
