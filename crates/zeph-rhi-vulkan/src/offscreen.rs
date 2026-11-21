use std::{mem::ManuallyDrop, rc::Rc};

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, Options, TextureFormat, TextureHandle, TextureSlots, TextureUpload,
};

use crate::{
    buffer::HostBuffer,
    commands::{Commands, LIGHTING_PASSES},
    context::{Gpu, OFFSCREEN_FORMAT, OFFSCREEN_USAGE, submission_retired},
    image::Image,
    lighting::Lighting,
    multisample::{self, RasterTargets},
    pipeline::BasicPipelines,
    presentation::subresource,
    target::{Destination, DrawTarget},
    texture::{Texture, TextureBindings},
};

const FORMAT: vk::SurfaceFormatKHR = vk::SurfaceFormatKHR {
    format: OFFSCREEN_FORMAT,
    color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR,
};

struct Resources {
    commands: Commands,
    lighting: Option<Lighting>,
    pipelines: BasicPipelines,
    textures: TextureSlots<Texture>,
    bindings: TextureBindings,
    color: Image,
    raster: RasterTargets,
    readback: Option<HostBuffer>,
}

pub struct VulkanOffscreen {
    resources: ManuallyDrop<Resources>,
    gpu: Rc<Gpu>,
    extent: vk::Extent2D,
    anti_aliasing: AntiAliasing,
    last_lighting_timings: Option<[f64; LIGHTING_PASSES]>,
    failed: bool,
    timing: bool,
}

impl VulkanOffscreen {
    pub const MAX_DIMENSION: u32 = 4096;

    pub fn new_with_options(extent: Extent, options: Options) -> Result<Self> {
        ensure!(
            extent.has_area(),
            "Vulkan offscreen extent must have nonzero area"
        );
        ensure!(
            extent.width <= Self::MAX_DIMENSION && extent.height <= Self::MAX_DIMENSION,
            "Vulkan offscreen extent {}x{} exceeds the limit of {}",
            extent.width,
            extent.height,
            Self::MAX_DIMENSION
        );
        let extent = vk::Extent2D {
            width: extent.width,
            height: extent.height,
        };
        let gpu = Rc::new(Gpu::new_headless(options)?);
        let anti_aliasing =
            multisample::negotiate(&gpu, OFFSCREEN_FORMAT, extent, options.anti_aliasing)?;
        let color = Image::new(
            gpu.clone(),
            extent,
            OFFSCREEN_FORMAT,
            OFFSCREEN_USAGE,
            subresource(vk::ImageAspectFlags::COLOR),
        )
        .context("create Vulkan offscreen color image")?;
        let raster = RasterTargets::new(gpu.clone(), extent, OFFSCREEN_FORMAT, anti_aliasing)?;
        let commands = Commands::new(gpu.clone(), options.gpu_timing)?;
        let bindings = TextureBindings::new(gpu.clone())?;
        let pipelines = BasicPipelines::new(
            gpu.clone(),
            OFFSCREEN_FORMAT,
            bindings.layout,
            anti_aliasing,
        )?;
        gpu.check_validation()?;
        Ok(Self {
            resources: ManuallyDrop::new(Resources {
                color,
                raster,
                commands,
                bindings,
                pipelines,
                textures: TextureSlots::default(),
                lighting: None,
                readback: None,
            }),
            gpu,
            extent,
            anti_aliasing,
            last_lighting_timings: None,
            failed: false,
            timing: options.gpu_timing,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.gpu.name
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        self.anti_aliasing
    }

    pub fn driver_info(&self) -> Option<&str> {
        Some(&self.gpu.driver_info)
    }

    pub fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.resources.bindings.supports_format(format)
    }

    pub fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        self.check_device()?;
        let resources = &mut *self.resources;
        let texture = resources.bindings.upload(upload)?;
        Ok(resources.textures.insert(texture))
    }

    pub fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.resources
            .textures
            .get(texture)
            .context("invalid Vulkan texture handle")?;
        self.resources.commands.wait()?;
        self.resources.textures.remove(texture);
        Ok(())
    }

    pub fn last_lighting_timings(&self) -> Option<[f64; LIGHTING_PASSES]> {
        self.last_lighting_timings
    }

    /// Returns tightly packed sRGB RGBA8 pixels in row order from the top left.
    pub fn draw_rgba8(&mut self, frame: Frame<'_>) -> Result<Vec<u8>> {
        self.run(frame, true)?;
        self.resources
            .readback
            .as_ref()
            .expect("offscreen readback was allocated")
            .read()
    }

    pub fn timed_frame(&mut self, frame: Frame<'_>) -> Result<f64> {
        ensure!(
            self.timing,
            "Vulkan offscreen frame timing requires GPU timestamps"
        );
        self.run(frame, false)?
            .context("missing Vulkan offscreen timestamps")
    }

    fn check_device(&self) -> Result<()> {
        ensure!(
            !self.failed,
            "Vulkan offscreen renderer must be recreated after a frame error"
        );
        self.gpu.check_validation()
    }

    fn run(&mut self, frame: Frame<'_>, pixels: bool) -> Result<Option<f64>> {
        self.last_lighting_timings = None;
        self.check_device()?;
        frame.with_cpu_visibility(|frame| {
            frame.validate()?;
            for texture in frame.draws.iter().filter_map(|draw| draw.texture) {
                self.resources
                    .textures
                    .get(texture)
                    .context("invalid Vulkan texture handle")?;
            }
            let result = self.render(frame, pixels);
            self.failed = result.is_err();
            result
        })
    }

    fn render(&mut self, frame: Frame<'_>, pixels: bool) -> Result<Option<f64>> {
        zeph_profile::scope!("ash Vulkan offscreen frame");
        let resources = &mut *self.resources;
        resources.commands.wait()?;
        if let Some(lighting) = &mut resources.lighting {
            lighting.on_wait(self.extent, FORMAT);
        }
        if let Some(frame) = frame.lighting {
            if resources.lighting.is_none() {
                resources.lighting = Some(Lighting::new(self.gpu.clone(), self.anti_aliasing)?);
            }
            resources
                .lighting
                .as_mut()
                .unwrap()
                .prepare(self.extent, FORMAT, frame)?;
        }
        let destination = if pixels {
            if resources.readback.is_none() {
                let bytes = self.extent.width as usize * self.extent.height as usize * 4;
                resources.readback = Some(
                    HostBuffer::new(
                        self.gpu.clone(),
                        bytes,
                        vk::BufferUsageFlags::TRANSFER_DST,
                        vk::MemoryPropertyFlags::HOST_CACHED,
                    )
                    .context("allocate Vulkan offscreen readback buffer")?,
                );
            }
            Destination::Readback(resources.readback.as_ref().unwrap())
        } else {
            Destination::Retain
        };
        let target = DrawTarget {
            extent: self.extent,
            color: resources.color.handle,
            color_view: resources.color.view,
            raster: &resources.raster,
            pipelines: &resources.pipelines,
            destination,
        };
        resources.commands.render(
            target,
            frame,
            &resources.textures,
            resources.lighting.as_mut(),
        )?;
        resources.commands.wait()?;
        let timings = resources.commands.elapsed_passes()?;
        self.gpu.check_validation()?;
        if frame.lighting.is_some() {
            self.last_lighting_timings = timings;
        }
        Ok(timings.map(|times| times.into_iter().sum()))
    }
}

impl Drop for VulkanOffscreen {
    fn drop(&mut self) {
        if submission_retired(self.resources.commands.wait_submission()) {
            unsafe { ManuallyDrop::drop(&mut self.resources) };
        }
    }
}

#[cfg(test)]
mod tests;
