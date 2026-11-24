use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use winit::window::Window;
use zeph_rhi::ascii::Source as AsciiSource;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, FrameOutput, FrameStatus, Options, Renderer, ScreenVertex,
    TemporalInput, TextureFormat, TextureHandle, TextureUpload,
};

mod ascii;
mod attachments;
mod buffer_queue;
mod fxaa;
mod lighting;
mod memory_report;
mod offscreen;
mod render;
#[cfg(feature = "render-bench")]
pub mod render_bench;
mod screen_overlay;
mod temporal_target;
mod texture;
mod timing;
mod viewport;
mod visibility;
mod visibility_probe;
mod weighted;

#[cfg(test)]
mod native_anisotropy_test;
#[cfg(test)]
mod native_bloom_test;
#[cfg(test)]
mod native_cascaded_shadows_test;
#[cfg(test)]
mod native_color_grade_test;
#[cfg(test)]
mod native_distance_fog_test;
#[cfg(test)]
mod native_fxaa_test;
#[cfg(test)]
mod native_hdr_material_test;
#[cfg(test)]
mod native_local_lights_test;
#[cfg(test)]
mod native_material_alpha_test;
#[cfg(test)]
mod native_material_detail_test;
#[cfg(test)]
mod native_msaa_test;
#[cfg(test)]
mod native_texture_test;

#[cfg(test)]
static NATIVE_GPU_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub use buffer_queue::WgpuBufferDevice;
pub use memory_report::{AllocatorMemory, BudgetSource, GpuMemoryReport, MemoryBudget, MemoryPool};
pub use offscreen::WgpuOffscreen;
use render::{FrameTarget, RenderDevice};
use temporal_target::TemporalTarget;
use viewport::temporal::TemporalRequest;
pub use viewport::{TemporalSubmission, ViewportGpuSample, ViewportSubmission, WgpuViewport};
pub use visibility_probe::VisibilityMeasurement;

pub struct WgpuRenderer {
    surface: wgpu::Surface<'static>,
    instance: wgpu::Instance,
    window: Arc<Window>,
    render: RenderDevice,
    config: wgpu::SurfaceConfiguration,
    extent: Extent,
    surface_configured: bool,
    depth: Option<(Extent, wgpu::TextureView)>,
    overlay: Option<screen_overlay::Overlay>,
    temporal: TemporalTarget,
    ascii: Option<ascii::AsciiPass>,
}

impl WgpuRenderer {
    pub fn new(window: Arc<Window>, options: Options) -> Result<Self> {
        Self::open(window, options, None)
    }

    pub fn new_with_ascii(window: Arc<Window>, options: Options) -> Result<Self> {
        Self::new_with_ascii_source(window, options, AsciiSource::Color)
    }

    pub fn new_with_ascii_source(
        window: Arc<Window>,
        options: Options,
        source: AsciiSource,
    ) -> Result<Self> {
        ensure!(
            options.anti_aliasing != AntiAliasing::Taa,
            "ASCII presentation does not use temporal jitter"
        );
        Self::open(window, options, Some(source))
    }

    fn open(window: Arc<Window>, options: Options, ascii: Option<AsciiSource>) -> Result<Self> {
        let instance = new_instance(
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone())),
            options.validation,
        )?;
        let surface = instance
            .create_surface(window.clone())
            .context("creating wgpu window surface")?;
        let adapter = request_adapter(&instance, Some(&surface))
            .context("requesting a wgpu adapter compatible with the window")?;
        let config = surface_config(&surface, &adapter)?;
        let render = RenderDevice::new(adapter, config.format, options, ascii.is_some())?;
        let ascii = ascii
            .map(|source| ascii::AsciiPass::new(&render, source))
            .transpose()?;
        let size = window.inner_size();

        Ok(Self {
            surface,
            instance,
            window,
            render,
            config,
            extent: Extent {
                width: size.width,
                height: size.height,
            },
            surface_configured: false,
            depth: None,
            overlay: None,
            temporal: TemporalTarget::default(),
            ascii,
        })
    }

    fn configure_surface(&mut self) -> Result<()> {
        self.render.check_extent(self.extent, "surface")?;
        if self.ascii.is_none()
            && self
                .depth
                .as_ref()
                .is_none_or(|(size, _)| *size != self.extent)
        {
            let depth = gpu_errors(&self.render.device, "creating wgpu surface depth", || {
                self.render.create_depth(self.extent)
            })?;
            self.depth = Some((self.extent, depth));
        }
        self.config.width = self.extent.width;
        self.config.height = self.extent.height;
        self.surface.configure(&self.render.device, &self.config);
        self.surface_configured = true;
        Ok(())
    }

    fn recreate_surface(&mut self) -> Result<()> {
        self.render.check_device()?;
        let surface = self
            .instance
            .create_surface(self.window.clone())
            .context("recreating lost wgpu window surface")?;
        let config = surface_config(&surface, &self.render.adapter)?;
        if config.format != self.config.format {
            self.render.rebuild_pipelines(config.format)?;
            if let Some(overlay) = &mut self.overlay {
                overlay.reformat(&self.render.device, config.format)?;
            }
            self.depth = None;
            if let Some(ascii) = &self.ascii {
                self.ascii = Some(ascii::AsciiPass::new(&self.render, ascii.source())?);
            }
        }
        self.surface = surface;
        self.config = config;
        self.surface_configured = false;
        self.temporal = TemporalTarget::default();
        Ok(())
    }

    fn acquire_surface(&mut self) -> Result<Option<(wgpu::SurfaceTexture, bool)>> {
        if !self.extent.has_area() {
            return Ok(None);
        }
        if !self.surface_configured {
            self.temporal.invalidate();
            self.configure_surface()?;
        }

        use wgpu::CurrentSurfaceTexture::*;
        match self.surface.get_current_texture() {
            Success(output) => Ok(Some((output, false))),
            Suboptimal(output) => Ok(Some((output, true))),
            Timeout | Occluded => Ok(None),
            Outdated => {
                self.surface_configured = false;
                Ok(None)
            }
            Lost => {
                self.recreate_surface()?;
                Ok(None)
            }
            Validation => bail!("wgpu surface acquisition failed validation"),
        }
    }

    fn present(&mut self, output: wgpu::SurfaceTexture, suboptimal: bool) {
        self.window.pre_present_notify();
        output.present();
        if suboptimal {
            self.surface_configured = false;
        }
    }

    fn draw_normal(
        &mut self,
        frame: Frame<'_>,
        acquired: Option<(wgpu::SurfaceTexture, bool)>,
    ) -> Result<FrameStatus> {
        if self.render.needs_expanded_cube(frame) {
            return frame.with_cpu_visibility(|frame| self.draw_normal(frame, acquired));
        }
        self.render.validate_frame(frame)?;
        let Some((output, suboptimal)) = (match acquired {
            Some(surface) => Some(surface),
            None => self.acquire_surface()?,
        }) else {
            return Ok(FrameStatus::Skipped);
        };
        self.render.prepare_passes(self.extent, frame)?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder =
            self.render
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Showcase commands"),
                });
        let depth = self
            .depth
            .as_ref()
            .map(|(_, view)| view)
            .context("missing wgpu depth attachment")?;
        let gpu_visibility = self.render.uses_visibility_compute(frame);
        let target = FrameTarget::new(&view, depth, FrameOutput::Surface);
        self.render
            .encode_target(&mut encoder, target, frame, None)?;
        if let Some(lighting) = frame.lighting {
            if let Some(timing) = &self.render.timing {
                timing.resolve_lighting(&mut encoder, lighting, gpu_visibility);
            }
        } else {
            if let Some(timing) = &self.render.timing {
                if gpu_visibility {
                    timing.resolve::<2>(&mut encoder);
                } else {
                    timing.resolve::<1>(&mut encoder);
                }
            }
        }
        Self::encode_overlay(self.overlay.as_ref(), &mut encoder, &view);
        let submission = self.render.submit_target(encoder, frame, false)?;
        self.present(output, suboptimal);
        let gpu_ns = self
            .render
            .timing
            .as_ref()
            .map(|timing| {
                if let Some(lighting) = frame.lighting {
                    timing
                        .read_lighting(&self.render.device, submission, lighting, gpu_visibility)
                        .map(|(passes, visibility)| passes.into_iter().sum::<f64>() + visibility)
                } else if gpu_visibility {
                    timing
                        .read::<2>(&self.render.device, submission)
                        .map(|[cull, draw]| cull + draw)
                } else {
                    timing
                        .read::<1>(&self.render.device, submission)
                        .map(|[draw]| draw)
                }
            })
            .transpose()?;
        Ok(FrameStatus::Presented { gpu_ns })
    }

    fn draw_temporal(
        &mut self,
        frame: Frame<'_>,
        request: TemporalRequest<'_>,
    ) -> Result<(FrameStatus, Option<u8>)> {
        self.render.check_device()?;
        let Some((output, suboptimal)) = self.acquire_surface()? else {
            self.temporal.invalidate();
            return Ok((FrameStatus::Skipped, None));
        };
        let Some(prepared) = self
            .temporal
            .prepare(&mut self.render, self.extent, request)?
        else {
            self.temporal.invalidate();
            return Ok((self.draw_normal(frame, Some((output, suboptimal)))?, None));
        };
        let overlay = self.overlay.as_ref();
        let (submission, samples) = gpu_errors(
            &self.render.device,
            "submitting wgpu surface temporal draw",
            || {
                let view = output.texture.create_view(&Default::default());
                let mut encoder =
                    self.render
                        .device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("Showcase temporal commands"),
                        });
                let samples =
                    self.temporal
                        .encode(prepared, &self.render, &mut encoder, &view, true)?;
                Self::encode_overlay(overlay, &mut encoder, &view);
                Ok::<_, anyhow::Error>((self.render.queue.submit([encoder.finish()]), samples))
            },
        )??;
        self.render.commit_frame(frame, true);
        self.temporal.commit();
        self.present(output, suboptimal);
        let gpu_ns = self
            .render
            .timing
            .as_ref()
            .map(|timing| {
                timing
                    .read::<1>(&self.render.device, submission)
                    .map(|[draw]| draw)
            })
            .transpose()?;
        Ok((FrameStatus::Presented { gpu_ns }, Some(samples)))
    }
}

impl Renderer for WgpuRenderer {
    fn adapter_name(&self) -> &str {
        &self.render.adapter_name
    }

    fn anti_aliasing(&self) -> AntiAliasing {
        self.temporal.anti_aliasing(&self.render)
    }

    fn driver_info(&self) -> Option<&str> {
        self.render.driver_info.as_deref()
    }

    fn resize(&mut self, extent: Extent) {
        if self.extent != extent {
            self.extent = extent;
            self.surface_configured = false;
            self.temporal = TemporalTarget::default();
        }
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.render.supports_texture_format(format)
    }

    fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        self.render.upload_texture(upload)
    }

    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        self.render.upload_textures(uploads)
    }

    fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.render.unload_texture(texture)
    }

    fn set_screen_overlay(&mut self, vertices: &[ScreenVertex]) -> Result<()> {
        self.update_overlay(vertices)
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<FrameStatus> {
        zeph_profile::scope!("wgpu present frame");
        self.temporal.invalidate();
        if self.ascii.is_some() {
            self.draw_ascii(frame)
        } else {
            self.draw_normal(frame, None)
        }
    }

    fn draw_with_temporal(
        &mut self,
        frame: Frame<'_>,
        input: Option<TemporalInput<'_>>,
        continuous: bool,
    ) -> Result<(FrameStatus, Option<u8>)> {
        let Some(request) = TemporalTarget::request(&self.render, frame, input, continuous) else {
            return Ok((self.draw(frame)?, None));
        };
        zeph_profile::scope!("wgpu present temporal frame");
        let result = self.draw_temporal(frame, request);
        if result.is_err() {
            self.temporal.invalidate();
        }
        result
    }
}

fn new_instance(
    mut descriptor: wgpu::InstanceDescriptor,
    validation: bool,
) -> Result<wgpu::Instance> {
    descriptor.backends = platform_backends().with_env();
    ensure!(
        descriptor
            .backends
            .intersects(wgpu::Instance::enabled_backend_features()),
        "requested wgpu backends {:?} are unavailable on this build",
        descriptor.backends
    );
    descriptor
        .flags
        .set(wgpu::InstanceFlags::VALIDATION, validation);
    Ok(wgpu::Instance::new(descriptor))
}

fn request_adapter(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface,
        ..Default::default()
    }))
}

fn gpu_errors<T>(device: &wgpu::Device, operation: &str, run: impl FnOnce() -> T) -> Result<T> {
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = run();
    let validation = pollster::block_on(validation.pop());
    let memory = pollster::block_on(memory.pop());
    let internal = pollster::block_on(internal.pop());
    if let Some(error) = internal.or(memory).or(validation) {
        bail!("{operation}: {error}");
    }
    Ok(value)
}

fn platform_backends() -> wgpu::Backends {
    if cfg!(target_os = "windows") {
        wgpu::Backends::DX12
    } else if cfg!(target_os = "macos") {
        wgpu::Backends::METAL
    } else {
        wgpu::Backends::VULKAN
    }
}

fn surface_config(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
) -> Result<wgpu::SurfaceConfiguration> {
    let capabilities = surface.get_capabilities(adapter);
    let format = capabilities
        .formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| capabilities.formats.first().copied())
        .context("wgpu adapter exposes no presentation formats for the window")?;

    Ok(wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: 0,
        height: 0,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: Vec::new(),
    })
}
