use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use winit::window::Window;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, FrameStatus, Options, PresentationStage, Renderer, TextureFormat,
    TextureHandle, TextureUpload, presentation_steps,
};

mod attachments;
mod buffer_queue;
mod lighting;
mod offscreen;
mod render;
mod texture;
mod timing;
mod viewport;
mod visibility;
mod visibility_probe;

#[cfg(test)]
mod native_msaa_test;
#[cfg(test)]
mod native_texture_test;

#[cfg(test)]
static NATIVE_GPU_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub use buffer_queue::WgpuBufferDevice;
pub use offscreen::WgpuOffscreen;
use render::RenderDevice;
use timing::LIGHTING_PASSES;
pub use viewport::WgpuViewport;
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
}

impl WgpuRenderer {
    pub fn new(window: Arc<Window>, options: Options) -> Result<Self> {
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
        let render = RenderDevice::new(adapter, config.format, options)?;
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
        })
    }

    fn configure_surface(&mut self) -> Result<()> {
        self.render.check_extent(self.extent, "surface")?;
        if self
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
            self.depth = None;
        }
        self.surface = surface;
        self.config = config;
        self.surface_configured = false;
        Ok(())
    }
}

impl Renderer for WgpuRenderer {
    fn adapter_name(&self) -> &str {
        &self.render.adapter_name
    }

    fn anti_aliasing(&self) -> AntiAliasing {
        self.render.anti_aliasing
    }

    fn driver_info(&self) -> Option<&str> {
        self.render.driver_info.as_deref()
    }

    fn resize(&mut self, extent: Extent) {
        if self.extent != extent {
            self.extent = extent;
            self.surface_configured = false;
        }
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.render.supports_texture_format(format)
    }

    fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        self.render.upload_texture(upload)
    }

    fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.render.unload_texture(texture)
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<FrameStatus> {
        zeph_profile::scope!("wgpu present frame");
        if frame.visibility.is_some() && !self.render.supports_visibility() {
            return frame.with_cpu_visibility(|frame| self.draw(frame));
        }
        self.render.validate_frame(frame)?;
        if !self.extent.has_area() {
            return Ok(FrameStatus::Skipped);
        }
        if !self.surface_configured {
            self.configure_surface()?;
        }

        use wgpu::CurrentSurfaceTexture::*;
        let (output, suboptimal) = match self.surface.get_current_texture() {
            Success(output) => (output, false),
            Suboptimal(output) => (output, true),
            Timeout | Occluded => return Ok(FrameStatus::Skipped),
            Outdated => {
                self.surface_configured = false;
                return Ok(FrameStatus::Skipped);
            }
            Lost => {
                self.recreate_surface()?;
                return Ok(FrameStatus::Skipped);
            }
            Validation => bail!("wgpu surface acquisition failed validation"),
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
        if frame.lighting.is_some() {
            self.render
                .encode_lighting(&mut encoder, &view, depth, frame, false)?;
            if let Some(timing) = &self.render.timing {
                timing.resolve::<LIGHTING_PASSES>(&mut encoder);
            }
        } else {
            self.render.write_vertices(frame);
            let present = presentation_steps(frame.is_textured(), frame.visibility.is_some()).any(
                |(stage, _)| match stage {
                    PresentationStage::Cull => {
                        self.render.encode_visibility(&mut encoder, frame);
                        false
                    }
                    PresentationStage::Draw => {
                        self.render.encode_pass(&mut encoder, &view, depth, frame);
                        false
                    }
                    PresentationStage::Present => true,
                },
            );
            ensure!(present, "presentation graph is missing a present stage");
            if let Some(timing) = &self.render.timing {
                if frame.visibility.is_some() {
                    timing.resolve::<2>(&mut encoder);
                } else {
                    timing.resolve::<1>(&mut encoder);
                }
            }
        }
        let submission = self.render.queue.submit([encoder.finish()]);
        self.window.pre_present_notify();
        output.present();
        if suboptimal {
            self.surface_configured = false;
        }
        let gpu_ns = self
            .render
            .timing
            .as_ref()
            .map(|timing| {
                if frame.lighting.is_some() {
                    timing
                        .read::<LIGHTING_PASSES>(&self.render.device, submission)
                        .map(|passes| passes.into_iter().sum())
                } else if frame.visibility.is_some() {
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
