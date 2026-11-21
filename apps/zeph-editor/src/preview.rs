use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use eframe::{egui, egui_wgpu, wgpu};
use zeph_asset::AssetId;
use zeph_render::{Project, SceneRenderer};
use zeph_rhi::{AntiAliasing, Extent, Frame, TextureFormat, TextureHandle, TextureUpload};
use zeph_rhi_wgpu::WgpuViewport;
use zeph_schedule::FIXED_HZ;

pub(super) const SIZE: Extent = Extent {
    width: 960,
    height: 600,
};

pub(super) type Preview = ScenePreview<ViewportTarget>;

pub(super) struct ViewportTarget {
    viewport: WgpuViewport,
    renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
    texture_id: egui::TextureId,
    requested_aa: AntiAliasing,
}

impl Drop for ViewportTarget {
    fn drop(&mut self) {
        self.renderer.write().free_texture(&self.texture_id);
    }
}

impl ViewportTarget {
    fn new(state: &egui_wgpu::RenderState, requested_aa: AntiAliasing) -> Result<Self> {
        let viewport = WgpuViewport::new_with_anti_aliasing(
            &state.adapter,
            &state.device,
            &state.queue,
            SIZE,
            requested_aa,
        )?;
        let texture_id = state.renderer.write().register_native_texture(
            &state.device,
            viewport.display_view(),
            wgpu::FilterMode::Linear,
        );
        Ok(Self {
            viewport,
            renderer: Arc::clone(&state.renderer),
            texture_id,
            requested_aa,
        })
    }
}

impl ScenePreview<ViewportTarget> {
    pub fn for_egui(state: &egui_wgpu::RenderState, requested_aa: AntiAliasing) -> Result<Self> {
        Ok(Self::new(ViewportTarget::new(state, requested_aa)?))
    }

    pub fn set_anti_aliasing(
        &mut self,
        state: &egui_wgpu::RenderState,
        requested_aa: AntiAliasing,
    ) -> Result<()> {
        if self.target.requested_aa != requested_aa {
            self.target = ViewportTarget::new(state, requested_aa)?;
            self.textures.clear();
        }
        Ok(())
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        self.target.viewport.anti_aliasing()
    }

    pub fn texture_id(&self) -> egui::TextureId {
        self.target.texture_id
    }

    pub fn adapter_name(&self) -> &str {
        self.target.viewport.adapter_name()
    }
}

pub(super) trait PreviewTarget {
    type Output;

    fn draw(&mut self, frame: Frame<'_>) -> Result<Self::Output>;
    fn supports_texture_format(&self, format: TextureFormat) -> bool;
    fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle>;
}

impl PreviewTarget for ViewportTarget {
    type Output = ();

    fn draw(&mut self, frame: Frame<'_>) -> Result<()> {
        self.viewport.draw(frame)
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.viewport.supports_texture_format(format)
    }

    fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        self.viewport.upload_texture(upload)
    }
}

pub(super) struct ScenePreview<T> {
    target: T,
    textures: HashMap<AssetId, TextureHandle>,
    scene: Option<SceneRenderer>,
    tick: u32,
}

impl<T: PreviewTarget> ScenePreview<T> {
    fn new(target: T) -> Self {
        Self {
            target,
            textures: HashMap::new(),
            scene: None,
            tick: 0,
        }
    }

    pub fn select(&mut self, project: &Project, index: usize) -> Result<()> {
        self.scene = Some(SceneRenderer::new(project, index)?);
        self.tick = 0;
        Ok(())
    }

    pub fn rebuild(&mut self, project: &Project, index: usize) -> Result<()> {
        let mut scene = SceneRenderer::new(project, index)?;
        // The schedule limits fixed updates per frame.
        for tick in 0..self.tick {
            scene.frame_at_current_pose(project, Extent::default(), tick_time(tick))?;
        }
        self.scene = Some(scene);
        Ok(())
    }

    pub fn step(&mut self) -> Result<()> {
        self.tick = self
            .tick
            .checked_add(1)
            .context("preview tick limit reached")?;
        Ok(())
    }

    pub fn render(&mut self, project: &Project, index: usize) -> Result<T::Output> {
        let binding = self.texture(project, index)?;
        let frame = self
            .scene
            .as_mut()
            .context("no preview scene")?
            .frame_at_current_pose(project, SIZE, tick_time(self.tick))?;
        frame.with_frame(binding, |frame| self.target.draw(frame))
    }

    pub fn tick(&self) -> u32 {
        self.tick
    }

    fn texture(&mut self, project: &Project, index: usize) -> Result<Option<TextureHandle>> {
        let Some(id) = project.scenes[index].texture_id() else {
            return Ok(None);
        };
        if let Some(&handle) = self.textures.get(id) {
            return Ok(Some(handle));
        }
        let (_, texture) = project
            .texture_assets()
            .find(|(candidate, _)| *candidate == id)
            .with_context(|| format!("missing cooked preview texture {id}"))?;
        let bc7 = if texture.srgb() {
            TextureFormat::Bc7Srgb
        } else {
            TextureFormat::Bc7Unorm
        };
        let pixels = texture.transcode(self.target.supports_texture_format(bc7))?;
        let format = match (pixels.bc7, pixels.srgb) {
            (true, _) => bc7,
            (false, true) => TextureFormat::Rgba8Srgb,
            (false, false) => TextureFormat::Rgba8Unorm,
        };
        let handle = self.target.upload_texture(TextureUpload {
            extent: Extent {
                width: pixels.width,
                height: pixels.height,
            },
            format,
            mips: &pixels.mips,
        })?;
        self.textures.insert(id.clone(), handle);
        Ok(Some(handle))
    }
}

fn tick_time(tick: u32) -> Duration {
    let nanos = (u64::from(tick) * 1_000_000_000).div_ceil(u64::from(FIXED_HZ));
    Duration::from_nanos(nanos)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use zeph_rhi_wgpu::WgpuOffscreen;

    impl PreviewTarget for WgpuOffscreen {
        type Output = egui::ColorImage;

        fn draw(&mut self, frame: Frame<'_>) -> Result<Self::Output> {
            let pixels = self.draw_rgba8(frame)?;
            Ok(egui::ColorImage::from_rgba_unmultiplied(
                [SIZE.width as usize, SIZE.height as usize],
                &pixels,
            ))
        }

        fn supports_texture_format(&self, format: TextureFormat) -> bool {
            self.supports_texture_format(format)
        }

        fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
            self.upload_texture(upload)
        }
    }

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn preview_steps_and_caches_textures_on_one_offscreen_device() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let mut preview = ScenePreview::new(WgpuOffscreen::new(SIZE, false)?);
        println!("Preview adapter {}", preview.target.adapter_name());
        let clear = project.scene_index(Some("clear"))?;
        preview.select(&project, clear)?;
        let initial = preview.render(&project, clear)?;
        for _ in 0..15 {
            preview.step()?;
            preview.render(&project, clear)?;
        }
        assert_ne!(
            preview.render(&project, clear)?.pixels[0],
            initial.pixels[0]
        );
        let cube = project.scene_index(Some("cube"))?;
        preview.select(&project, cube)?;
        let initial = preview.render(&project, cube)?;
        for _ in 0..14 {
            preview.step()?;
            preview.render(&project, cube)?;
        }
        preview.step()?;
        let advanced = preview.render(&project, cube)?;
        assert_ne!(advanced.pixels, initial.pixels);
        preview.rebuild(&project, cube)?;
        assert_eq!(preview.tick(), 15);
        assert_eq!(preview.render(&project, cube)?.pixels, advanced.pixels);

        let checker = project.scene_index(Some("checker"))?;
        preview.select(&project, checker)?;
        assert_eq!(preview.tick(), 0);
        let checker_image = preview.render(&project, checker)?;
        assert!(
            checker_image
                .pixels
                .iter()
                .any(|pixel| *pixel != checker_image.pixels[0])
        );
        assert_eq!(preview.textures.len(), 1);
        let tiles = project.scene_index(Some("sprite-tiles"))?;
        preview.select(&project, tiles)?;
        assert_ne!(
            preview.render(&project, tiles)?.pixels,
            checker_image.pixels
        );
        assert_eq!(preview.textures.len(), 1);
        let plugin = project.scene_index(Some("plugin-motion"))?;
        preview.select(&project, plugin)?;
        let initial = preview.render(&project, plugin)?;
        for _ in 0..12 {
            preview.step()?;
        }
        assert_ne!(preview.render(&project, plugin)?.pixels, initial.pixels);
        assert_eq!(preview.textures.len(), 1);
        Ok(())
    }
}
