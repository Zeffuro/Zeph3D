#![cfg(any(target_os = "windows", target_os = "linux"))]

mod buffer;
mod buffer_queue;
mod commands;
mod context;
mod image;
mod lighting;
mod multisample;
mod offscreen;
mod pipeline;
mod presentation;
mod target;
mod texture;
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
    AntiAliasing, Extent, Frame, FrameStatus, Options, Renderer, TextureFormat, TextureHandle,
    TextureSlots, TextureUpload,
};

use commands::Commands;
use context::{Gpu, submission_retired};
use lighting::Lighting;
use presentation::Presentation;
use texture::{Texture, TextureBindings};
use wsi::WsiSubmission;

pub use buffer_queue::VulkanBufferDevice;
pub use offscreen::VulkanOffscreen;

struct RenderResources {
    presentation: Option<Presentation>,
    lighting: Option<Lighting>,
    commands: Commands,
    textures: TextureSlots<Texture>,
    texture_bindings: TextureBindings,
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
    dirty: bool,
    failed: bool,
}

impl VulkanRenderer {
    pub fn new(window: Arc<Window>, options: Options) -> Result<Self> {
        let size = window.inner_size();
        let extent = Extent {
            width: size.width,
            height: size.height,
        };
        let gpu = Rc::new(Gpu::new(window, options)?);
        let anti_aliasing =
            Presentation::negotiate_anti_aliasing(&gpu, extent, options.anti_aliasing)?;
        let commands = Commands::new(gpu.clone(), options.gpu_timing)?;
        let texture_bindings = TextureBindings::new(gpu.clone())?;
        Ok(Self {
            resources: ManuallyDrop::new(RenderResources {
                presentation: None,
                lighting: None,
                commands,
                textures: TextureSlots::default(),
                texture_bindings,
            }),
            gpu,
            extent,
            requested_aa: options.anti_aliasing,
            anti_aliasing,
            dirty: true,
            failed: false,
        })
    }

    fn rebuild(&mut self) -> Result<()> {
        let resources = &mut *self.resources;
        resources
            .retire()
            .context("retire Vulkan swapchain resources")?;
        let previous = resources
            .presentation
            .as_ref()
            .map_or_else(vk::SwapchainKHR::null, |surface| surface.handle);
        match Presentation::new(
            self.gpu.clone(),
            self.extent,
            previous,
            resources.texture_bindings.layout,
            self.requested_aa,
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
    fn draw_frame(&mut self, frame: Frame<'_>) -> Result<FrameStatus> {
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
        if let Some(lighting) = &mut resources.lighting {
            lighting.on_wait(surface.extent, surface.format);
        }
        if let Some(frame) = frame.lighting {
            if resources.lighting.is_none() {
                resources.lighting = Some(Lighting::new(self.gpu.clone(), self.anti_aliasing)?);
            }
            resources
                .lighting
                .as_mut()
                .expect("lighting resources were initialized")
                .prepare(surface.extent, surface.format, frame)?;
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
        resources
            .commands
            .render(
                surface.target(&surface.images[index as usize]),
                frame,
                &resources.textures,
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
        let info = vk::PresentInfoKHR::default()
            .wait_semaphores(&wait)
            .swapchains(&swapchains)
            .image_indices(&indices)
            .push_next(&mut completion);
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
    fn adapter_name(&self) -> &str {
        &self.gpu.name
    }

    fn anti_aliasing(&self) -> AntiAliasing {
        self.anti_aliasing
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
        ensure!(
            !self.failed,
            "Vulkan renderer must be recreated after a frame error"
        );
        let texture = self.resources.texture_bindings.upload(upload)?;
        Ok(self.resources.textures.insert(texture))
    }

    fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.resources
            .textures
            .get(texture)
            .context("invalid Vulkan texture handle")?;
        self.resources.commands.wait()?;
        self.resources.textures.remove(texture);
        Ok(())
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<FrameStatus> {
        if frame.visibility.is_some() {
            return frame.with_cpu_visibility(|frame| self.draw(frame));
        }
        frame.validate()?;
        ensure!(
            !self.failed,
            "Vulkan renderer must be recreated after a frame error"
        );
        for texture in frame.draws.iter().filter_map(|draw| draw.texture) {
            self.resources
                .textures
                .get(texture)
                .context("invalid Vulkan texture handle")?;
        }
        let result = self.draw_frame(frame);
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
