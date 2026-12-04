#![cfg(any(target_os = "windows", target_os = "linux"))]

mod ascii;
mod buffer;
mod buffer_queue;
mod commands;
mod context;
mod draw_descriptors;
mod fxaa;
mod image;
mod lighting;
mod multisample;
mod offscreen;
mod oit;
mod pipeline;
mod presentation;
mod radiance_2d;
#[cfg(feature = "render-bench")]
pub mod render_bench;
mod screen_overlay;
mod target;
mod terrain;
mod texture;
mod visibility;
mod wsi;

use std::{
    mem::ManuallyDrop,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};

use anyhow::{Context, Result, ensure};
use ash::vk;
use winit::window::Window;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, FrameStatus, Options, OwnedTextureUpload, Renderer, ScreenVertex,
    TextureFormat, TextureHandle, TextureSlots, TextureUpload,
};

use commands::Commands;
use context::{Gpu, submission_retired};
use lighting::Lighting;
use presentation::Presentation;
use texture::{Texture, TextureBindings, environment_view};
use wsi::WsiSubmission;

pub use buffer_queue::VulkanBufferDevice;
pub use offscreen::VulkanOffscreen;

struct RenderResources {
    presentation: Option<Presentation>,
    lighting: Option<Lighting>,
    commands: Commands,
    textures: TextureSlots<Texture>,
    texture_bindings: TextureBindings,
    overlay: Option<screen_overlay::Overlay>,
}

impl RenderResources {
    fn retire(&mut self) -> ash::prelude::VkResult<()> {
        let results = [
            self.commands.wait_submission(),
            self.commands.retire_acquire(),
            self.presentation
                .as_mut()
                .map_or(Ok(()), Presentation::retire_pending),
        ];
        results
            .into_iter()
            .find(|result| !submission_retired(*result))
            .unwrap_or_else(|| results.into_iter().collect())
    }
}

pub struct VulkanRenderer {
    resources: ManuallyDrop<RenderResources>,
    gpu: Rc<Gpu>,
    extent: Extent,
    requested_aa: AntiAliasing,
    anti_aliasing: AntiAliasing,
    immediate_supported: bool,
    present_mode: vk::PresentModeKHR,
    ascii: Option<zeph_rhi::ascii::Source>,
    dirty: bool,
    failed: bool,
    overlay_vertices: Vec<ScreenVertex>,
    overlay_dirty: bool,
}

impl VulkanRenderer {
    pub fn new(window: Arc<Window>, options: Options) -> Result<Self> {
        Self::with_ascii(window, options, None)
    }

    pub fn new_with_ascii(window: Arc<Window>, options: Options) -> Result<Self> {
        Self::new_with_ascii_source(window, options, zeph_rhi::ascii::Source::Color)
    }

    pub fn new_with_ascii_source(
        window: Arc<Window>,
        options: Options,
        source: zeph_rhi::ascii::Source,
    ) -> Result<Self> {
        Self::with_ascii(window, options, Some(source))
    }

    fn with_ascii(
        window: Arc<Window>,
        options: Options,
        ascii: Option<zeph_rhi::ascii::Source>,
    ) -> Result<Self> {
        let size = window.inner_size();
        let extent = Extent {
            width: size.width,
            height: size.height,
        };
        let gpu = Rc::new(Gpu::new(window, options)?);
        let anti_aliasing =
            Presentation::negotiate_anti_aliasing(&gpu, extent, options.anti_aliasing, ascii)?;
        let commands = Commands::new(gpu.clone(), options.gpu_timing)?;
        let texture_bindings = TextureBindings::new(gpu.clone())?;
        let immediate_supported = gpu.supports_immediate_presentation()?;
        Ok(Self {
            resources: ManuallyDrop::new(RenderResources {
                presentation: None,
                lighting: None,
                commands,
                textures: TextureSlots::default(),
                texture_bindings,
                overlay: None,
            }),
            gpu,
            extent,
            requested_aa: options.anti_aliasing,
            anti_aliasing,
            immediate_supported,
            present_mode: vk::PresentModeKHR::FIFO,
            ascii,
            dirty: true,
            failed: false,
            overlay_vertices: Vec::new(),
            overlay_dirty: false,
        })
    }

    fn rebuild(&mut self) -> Result<()> {
        let resources = &mut *self.resources;
        resources
            .retire()
            .context("retire Vulkan swapchain resources")?;
        resources.commands.retire_oit();
        let previous = resources
            .presentation
            .as_ref()
            .map_or_else(vk::SwapchainKHR::null, |surface| surface.handle);
        self.immediate_supported = self.gpu.supports_immediate_presentation()?;
        if !self.immediate_supported {
            self.present_mode = vk::PresentModeKHR::FIFO;
        }
        match Presentation::new(
            self.gpu.clone(),
            self.extent,
            previous,
            &resources.texture_bindings,
            self.requested_aa,
            self.ascii,
            self.present_mode,
        ) {
            Ok(Some(replacement)) => {
                if self.anti_aliasing != replacement.anti_aliasing {
                    resources.lighting = None;
                    self.anti_aliasing = replacement.anti_aliasing;
                }
                resources.presentation = Some(replacement);
                self.dirty = false;
            }
            Ok(None) => {}
            Err(error) => {
                resources.presentation = None;
                return Err(error);
            }
        }
        Ok(())
    }
    fn draw_frame(
        &mut self,
        frame: Frame<'_>,
        environment_view: Option<vk::ImageView>,
    ) -> Result<FrameStatus> {
        zeph_profile::scope!("ash Vulkan present frame");
        self.gpu.check_validation()?;
        if !self.extent.has_area() {
            return Ok(FrameStatus::Skipped);
        }
        if self.dirty {
            self.rebuild()?;
            if self.dirty {
                return Ok(FrameStatus::Skipped);
            }
        }
        let resources = &mut *self.resources;
        let surface = resources
            .presentation
            .as_mut()
            .context("missing Vulkan swapchain")?;
        resources.commands.wait()?;
        if !self.overlay_vertices.is_empty()
            && resources
                .overlay
                .as_ref()
                .is_none_or(|overlay| overlay.format != surface.format.format)
        {
            resources.overlay = Some(screen_overlay::Overlay::new(
                self.gpu.clone(),
                surface.format.format,
            )?);
            self.overlay_dirty = true;
        }
        if self.overlay_dirty
            && let Some(overlay) = &mut resources.overlay
        {
            overlay.write(&self.overlay_vertices)?;
            self.overlay_dirty = false;
        }
        let extent = surface.scene_extent();
        let format = surface.scene_format();
        if let Some(lighting) = &mut resources.lighting {
            lighting.on_wait(extent, format);
        }
        if let Some(frame) = frame.lighting {
            if resources.lighting.is_none() {
                resources.lighting = Some(Lighting::new(self.gpu.clone(), self.anti_aliasing)?);
            }
            resources
                .lighting
                .as_mut()
                .expect("lighting resources were initialized")
                .prepare(extent, format, frame, environment_view, &resources.textures)?;
        }
        let acquired = unsafe {
            self.gpu.swapchain().acquire_next_image(
                surface.handle,
                100_000_000,
                vk::Semaphore::null(),
                resources.commands.acquire,
            )
        };
        let (index, suboptimal) = match acquired {
            Ok(result) => {
                resources.commands.on_acquire();
                resources
                    .commands
                    .wait_acquire()
                    .context("wait for Vulkan swapchain acquisition")?;
                result
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.dirty = true;
                return Ok(FrameStatus::Skipped);
            }
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => return Ok(FrameStatus::Skipped),
            Err(error) => return Err(error).context("acquire Vulkan swapchain image"),
        };
        let target = &mut surface.images[index as usize];
        target.prepare_present(&self.gpu)?;
        let mut target = surface.target(&surface.images[index as usize]);
        target.overlay = resources
            .overlay
            .as_ref()
            .filter(|overlay| overlay.visible());
        resources
            .commands
            .render(
                target,
                frame,
                &resources.textures,
                &mut resources.texture_bindings,
                resources.lighting.as_mut(),
            )
            .context("record and submit Vulkan frame")?;
        self.gpu.prepare_present();
        let target = &mut surface.images[index as usize];
        let wait = [target.rendered];
        let swapchains = [surface.handle];
        let indices = [index];
        let fences = [target.fence];
        let mut completion = vk::SwapchainPresentFenceInfoEXT::default().fences(&fences);
        let mut info = vk::PresentInfoKHR::default()
            .wait_semaphores(&wait)
            .swapchains(&swapchains)
            .image_indices(&indices);
        if self.gpu.present_fences {
            info = info.push_next(&mut completion);
        }
        let result = unsafe { self.gpu.swapchain().queue_present(self.gpu.queue, &info) };
        target.submission = WsiSubmission::from_present(result);
        match result {
            Ok(changed) => self.dirty = suboptimal || changed,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.dirty = true;
                return Ok(FrameStatus::Skipped);
            }
            Err(error) => return Err(error).context("present Vulkan swapchain image"),
        }
        let gpu_ns = resources.commands.elapsed_ns()?;
        self.gpu.check_validation()?;
        Ok(FrameStatus::Presented { gpu_ns })
    }
}

impl Renderer for VulkanRenderer {
    fn set_screen_overlay(&mut self, vertices: &[ScreenVertex]) -> Result<()> {
        ensure!(
            vertices.len() <= zeph_rhi::MAX_SCREEN_OVERLAY_VERTICES
                && vertices.len().is_multiple_of(3),
            "invalid screen overlay vertex count"
        );
        self.overlay_vertices.clear();
        self.overlay_vertices.extend_from_slice(vertices);
        self.overlay_dirty = true;
        Ok(())
    }

    fn adapter_name(&self) -> &str {
        &self.gpu.name
    }

    fn vsync_enabled(&self) -> bool {
        self.present_mode != vk::PresentModeKHR::IMMEDIATE
    }

    fn vsync_off_unavailable(&self) -> Option<&'static str> {
        (!self.immediate_supported).then_some("Immediate presentation unavailable")
    }

    fn set_vsync(&mut self, enabled: bool) {
        let mode = if enabled || !self.immediate_supported {
            vk::PresentModeKHR::FIFO
        } else {
            vk::PresentModeKHR::IMMEDIATE
        };
        self.dirty |= self.present_mode != mode;
        self.present_mode = mode;
    }

    fn anti_aliasing(&self) -> AntiAliasing {
        self.anti_aliasing
    }

    fn supports_msaa4x(&self) -> bool {
        Presentation::negotiate_anti_aliasing(
            &self.gpu,
            self.extent,
            AntiAliasing::Msaa4x,
            self.ascii,
        )
        .is_ok_and(|mode| mode == AntiAliasing::Msaa4x)
    }

    fn driver_info(&self) -> Option<&str> {
        Some(&self.gpu.driver_info)
    }

    fn resize(&mut self, extent: Extent) {
        self.dirty |= self.extent != extent;
        self.extent = extent;
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.resources.texture_bindings.supports_format(format)
    }

    fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        Ok(self.upload_textures(&[upload])?.remove(0))
    }

    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        ensure!(
            !self.failed,
            "Vulkan renderer must be recreated after a frame error"
        );
        let textures = self.resources.texture_bindings.upload(uploads)?;
        Ok(textures
            .into_iter()
            .map(|texture| self.resources.textures.insert(texture))
            .collect())
    }

    fn begin_texture_upload(&mut self, upload: OwnedTextureUpload) -> Result<()> {
        ensure!(
            !self.failed,
            "Vulkan renderer must be recreated after a frame error"
        );
        self.resources
            .texture_bindings
            .begin_upload(upload.as_upload())
    }

    fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        ensure!(
            !self.failed,
            "Vulkan renderer must be recreated after a frame error"
        );
        let resources = &mut *self.resources;
        Ok(resources
            .texture_bindings
            .poll_upload()?
            .map(|texture| resources.textures.insert(texture)))
    }

    fn discard_texture_upload(&mut self) -> Result<()> {
        self.resources.texture_bindings.retire_pending()
    }

    fn wait_for_texture_work(&mut self) -> Result<()> {
        self.resources.commands.wait()
    }

    fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        let array_view = self
            .resources
            .textures
            .get(texture)
            .context("invalid Vulkan texture handle")?
            .array_view;
        let resources = &mut *self.resources;
        resources.commands.retire_texture(texture)?;
        if let Some(lighting) = &mut resources.lighting {
            lighting.retire_texture(texture, array_view)?;
        }
        resources.textures.remove(texture);
        Ok(())
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<FrameStatus> {
        if frame.visibility.is_some_and(|batch| batch.mesh().is_none()) {
            return frame.with_cpu_visibility(|frame| self.draw(frame));
        }
        frame.validate()?;
        ensure!(
            !self.failed,
            "Vulkan renderer must be recreated after a frame error"
        );
        for texture in frame.texture_handles() {
            self.resources
                .textures
                .get(texture)
                .context("invalid Vulkan texture handle")?;
        }
        let environment_view = environment_view(
            &self.resources.textures,
            frame.lighting.and_then(|lighting| lighting.environment),
        )?;
        let result = self.draw_frame(frame, environment_view);
        self.failed = result.is_err();
        result
    }

    fn finish(mut self: Box<Self>) -> Result<()> {
        let errors = self.gpu.validation_errors().clone();
        let render = self
            .resources
            .retire()
            .context("retire Vulkan renderer resources");
        let upload = self.resources.texture_bindings.retire_pending();
        drop(self);
        render?;
        upload?;
        let count = errors.load(Ordering::Relaxed);
        ensure!(count == 0, "Vulkan validation reported {count} error(s)");
        Ok(())
    }
}

impl Drop for VulkanRenderer {
    fn drop(&mut self) {
        // The queue may still reference these resources if retirement is unconfirmed.
        if submission_retired(self.resources.retire()) {
            unsafe { ManuallyDrop::drop(&mut self.resources) };
        }
    }
}
