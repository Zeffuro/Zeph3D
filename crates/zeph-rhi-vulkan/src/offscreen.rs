use std::{
    mem::ManuallyDrop,
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, LIGHTING_PASSES, Options, OwnedTextureUpload, TextureFormat,
    TextureHandle, TextureSlots, TextureUpload, ascii,
};

use crate::{
    ascii::{AsciiOutput, AsciiPass, CELL_FORMAT, cell_extent},
    buffer::HostBuffer,
    commands::Commands,
    context::{Gpu, OFFSCREEN_FORMAT, OFFSCREEN_USAGE, submission_retired},
    image::Image,
    lighting::Lighting,
    multisample::{self, RasterTargets},
    pipeline::BasicPipelines,
    presentation::subresource,
    target::{Destination, DrawTarget},
    texture::{Texture, TextureBindings, environment_view},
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
    ascii: Option<AsciiPass>,
    raster: RasterTargets,
    readback: Option<HostBuffer>,
}

pub struct VulkanOffscreen {
    resources: ManuallyDrop<Resources>,
    gpu: Rc<Gpu>,
    extent: vk::Extent2D,
    scene_extent: vk::Extent2D,
    scene_format: vk::SurfaceFormatKHR,
    anti_aliasing: AntiAliasing,
    last_lighting_timings: Option<[f64; LIGHTING_PASSES]>,
    renderer_prepare_time: Option<Duration>,
    failed: bool,
    timing: bool,
}

impl VulkanOffscreen {
    pub const MAX_DIMENSION: u32 = 4096;

    pub fn new_with_options(extent: Extent, options: Options) -> Result<Self> {
        Self::open(extent, options, None)
    }

    pub fn new_with_ascii_depth(extent: Extent, options: Options) -> Result<Self> {
        Self::new_with_ascii_source(extent, options, ascii::Source::Depth)
    }

    pub fn new_with_ascii_source(
        extent: Extent,
        options: Options,
        source: ascii::Source,
    ) -> Result<Self> {
        ensure!(
            options.anti_aliasing != AntiAliasing::Taa && !options.gpu_timing,
            "ASCII readback uses spatial anti-aliasing without per-pass GPU timings"
        );
        Self::open(extent, options, Some(source))
    }

    fn open(extent: Extent, options: Options, ascii: Option<ascii::Source>) -> Result<Self> {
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
        let (scene_extent, scene_format) = ascii.map_or((extent, FORMAT), |source| {
            (cell_extent(extent, source), CELL_FORMAT)
        });
        let sampled_depth = ascii == Some(ascii::Source::Depth);
        let (raster, anti_aliasing) = if sampled_depth {
            let mode = multisample::negotiate_with_depth_sampling(
                &gpu,
                scene_format.format,
                scene_extent,
                options.anti_aliasing,
                true,
            )?;
            (
                RasterTargets::with_depth_sampling(
                    gpu.clone(),
                    scene_extent,
                    scene_format.format,
                    mode,
                    true,
                )?,
                mode,
            )
        } else {
            let mode = multisample::negotiate(
                &gpu,
                scene_format.format,
                scene_extent,
                options.anti_aliasing,
            )?;
            (
                RasterTargets::new(gpu.clone(), scene_extent, scene_format.format, mode)?,
                mode,
            )
        };
        let color = Image::new(
            gpu.clone(),
            extent,
            OFFSCREEN_FORMAT,
            OFFSCREEN_USAGE,
            subresource(vk::ImageAspectFlags::COLOR),
        )
        .context("create Vulkan offscreen color image")?;
        let ascii = ascii
            .map(|source| {
                AsciiPass::new(
                    gpu.clone(),
                    scene_extent,
                    OFFSCREEN_FORMAT,
                    source,
                    sampled_depth.then_some((raster.depth.view, anti_aliasing)),
                )
            })
            .transpose()?;
        let commands = Commands::new(gpu.clone(), options.gpu_timing)?;
        let bindings = TextureBindings::new(gpu.clone())?;
        let pipelines =
            BasicPipelines::new(gpu.clone(), scene_format.format, &bindings, anti_aliasing)?;
        gpu.check_validation()?;
        Ok(Self {
            resources: ManuallyDrop::new(Resources {
                color,
                ascii,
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
            scene_extent,
            scene_format,
            anti_aliasing,
            last_lighting_timings: None,
            renderer_prepare_time: None,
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
        Ok(self.upload_textures(&[upload])?.remove(0))
    }

    pub fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        self.check_device()?;
        let resources = &mut *self.resources;
        let textures = resources.bindings.upload(uploads)?;
        Ok(textures
            .into_iter()
            .map(|texture| resources.textures.insert(texture))
            .collect())
    }

    /// Submits one texture on the graphics queue without waiting for its fence.
    pub fn begin_texture_upload(&mut self, upload: OwnedTextureUpload) -> Result<()> {
        self.check_device()?;
        self.resources.bindings.begin_upload(upload.as_upload())
    }

    pub fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        self.check_device()?;
        let resources = &mut *self.resources;
        Ok(resources
            .bindings
            .poll_upload()?
            .map(|texture| resources.textures.insert(texture)))
    }

    pub fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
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

    pub fn last_lighting_timings(&self) -> Option<[f64; LIGHTING_PASSES]> {
        self.last_lighting_timings
    }

    pub fn renderer_prepare_time(&self) -> Option<Duration> {
        self.renderer_prepare_time
    }

    /// Indexed mesh bytes copied from staging in the last submitted frame.
    pub fn indexed_mesh_upload_bytes(&self) -> usize {
        self.resources.commands.indexed_mesh_upload_bytes()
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
        let mut run = |frame: Frame<'_>| {
            frame.validate()?;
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
            let result = self.render(frame, pixels, environment_view);
            self.failed = result.is_err();
            result
        };
        if frame.visibility.is_some_and(|batch| batch.mesh().is_none()) {
            frame.with_cpu_visibility(run)
        } else {
            run(frame)
        }
    }

    fn render(
        &mut self,
        frame: Frame<'_>,
        pixels: bool,
        environment_view: Option<vk::ImageView>,
    ) -> Result<Option<f64>> {
        zeph_profile::scope!("ash Vulkan offscreen frame");
        let resources = &mut *self.resources;
        resources.commands.wait()?;
        self.renderer_prepare_time = None;
        if let Some(lighting) = &mut resources.lighting {
            lighting.on_wait(self.scene_extent, self.scene_format);
        }
        if let Some(frame) = frame.lighting {
            let prepare_start = (self.timing && !pixels).then(Instant::now);
            if resources.lighting.is_none() {
                resources.lighting = Some(Lighting::new(self.gpu.clone(), self.anti_aliasing)?);
            }
            resources.lighting.as_mut().unwrap().prepare(
                self.scene_extent,
                self.scene_format,
                frame,
                environment_view,
                &resources.textures,
            )?;
            self.renderer_prepare_time = prepare_start.map(|start| start.elapsed());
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
            overlay: None,
            ascii: resources.ascii.as_ref().map(|pass| AsciiOutput {
                image: resources.color.handle,
                view: resources.color.view,
                extent: self.extent,
                format: FORMAT,
                pass,
            }),
            extent: self.scene_extent,
            format: self.scene_format,
            color: resources
                .ascii
                .as_ref()
                .map_or(resources.color.handle, |pass| pass.cells.handle),
            color_view: resources
                .ascii
                .as_ref()
                .map_or(resources.color.view, |pass| pass.cells.view),
            raster: &resources.raster,
            pipelines: &resources.pipelines,
            destination,
        };
        resources.commands.render(
            target,
            frame,
            &resources.textures,
            &mut resources.bindings,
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
