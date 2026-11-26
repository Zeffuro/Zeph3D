use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use winit::window::Window;
use zeph_rhi::ascii::Source as AsciiSource;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, FrameOutput, FrameStatus, LatencyInput, Options,
    PresentedLightingTimings, ReflexMode, ReflexReport, Renderer, ScreenVertex, TemporalInput,
    TextureFormat, TextureHandle, TextureUpload,
};

mod ascii;
mod attachments;
mod buffer_queue;
#[cfg(windows)]
mod dlss;
#[cfg(windows)]
mod fsr;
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

enum WindowFrame {
    Surface(wgpu::SurfaceTexture, bool),
    #[cfg(windows)]
    Streamline(wgpu::Texture),
}

impl WindowFrame {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(surface, _) => &surface.texture,
            #[cfg(windows)]
            Self::Streamline(color) => color,
        }
    }

    fn prepare_present(&self, _encoder: &mut wgpu::CommandEncoder) {
        #[cfg(windows)]
        if let Self::Streamline(texture) = self {
            _encoder.transition_resources(
                std::iter::empty(),
                [wgpu::TextureTransition {
                    texture,
                    selector: None,
                    state: wgpu::TextureUses::COPY_SRC,
                }]
                .into_iter(),
            );
        }
    }
}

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
    presented_lighting: Option<PresentedLightingTimings>,
    presented_upscaling: bool,
}

#[cfg(windows)]
impl Drop for WgpuRenderer {
    fn drop(&mut self) {
        if self.render.streamline.get_mut().is_some() || self.render.fsr.get_mut().is_some() {
            if let Err(error) = dlss::drain(&self.render.device) {
                eprintln!("Closing temporal upscaling: {error:#}");
            }
            drop(self.render.streamline.get_mut().take());
            drop(self.render.fsr.get_mut().take());
        }
    }
}

impl WgpuRenderer {
    pub fn new(window: Arc<Window>, options: Options) -> Result<Self> {
        Self::open(window, options, None, platform_backends())
    }

    #[cfg(windows)]
    pub fn new_with_streamline(
        window: Arc<Window>,
        options: Options,
        dlss: bool,
        reflex: ReflexMode,
        frame_generation: bool,
    ) -> Result<Self> {
        let mut renderer = Self::open(window, options, None, wgpu::Backends::DX12)?;
        let open = |generation| {
            gpu_errors(&renderer.render.device, "opening Streamline", || {
                dlss::Streamline::new(
                    &renderer.render,
                    &renderer.window,
                    renderer.extent,
                    dlss,
                    reflex,
                    generation,
                )
            })?
        };
        let streamline = match open(frame_generation) {
            Err(error) if frame_generation => {
                eprintln!("Frame Generation unavailable: {error:#}");
                open(false)?
            }
            result => result?,
        };
        if let Some(input) = streamline.input() {
            renderer.render.requested_aa = AntiAliasing::Taa;
            renderer.render.rebuild_pipelines(renderer.config.format)?;
            eprintln!(
                "DLSS Quality: {}x{} -> {}x{}",
                input.width,
                input.height,
                streamline.output().width,
                streamline.output().height
            );
        }
        renderer.render.streamline.replace(Some(streamline));
        Ok(renderer)
    }

    #[cfg(windows)]
    pub fn dlss_enabled(&self) -> bool {
        self.render
            .streamline
            .borrow()
            .as_ref()
            .and_then(dlss::Streamline::input)
            .is_some()
    }

    #[cfg(windows)]
    pub fn new_with_fsr(window: Arc<Window>, options: Options) -> Result<Self> {
        let mut renderer = Self::open(window, options, None, wgpu::Backends::DX12)?;
        renderer.enable_fsr()?;
        Ok(renderer)
    }

    #[cfg(windows)]
    pub fn enable_fsr(&mut self) -> Result<()> {
        ensure!(
            !self.dlss_enabled(),
            "FidelityFX and DLSS share the temporal upscale pass"
        );
        let fsr = gpu_errors(&self.render.device, "opening FidelityFX", || {
            fsr::Fsr::new(&self.render, self.extent)
        })??;
        self.render.requested_aa = AntiAliasing::Taa;
        self.render.rebuild_pipelines(self.config.format)?;
        self.render.fsr.replace(Some(fsr));
        Ok(())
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
        Self::open(window, options, Some(source), platform_backends())
    }

    fn open(
        window: Arc<Window>,
        options: Options,
        ascii: Option<AsciiSource>,
        backends: wgpu::Backends,
    ) -> Result<Self> {
        let instance = new_instance_with_backends(
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone())),
            options.validation,
            backends,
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
            presented_lighting: None,
            presented_upscaling: false,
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
        #[cfg(windows)]
        if let Some(fsr) = self.render.fsr.borrow_mut().as_mut() {
            fsr.resize(&self.render, self.extent)?;
        }
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow_mut().as_mut() {
            streamline.resize(&self.render, self.extent)?;
            self.surface_configured = true;
            return Ok(());
        }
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

    fn acquire_surface(&mut self) -> Result<Option<WindowFrame>> {
        if !self.extent.has_area() {
            return Ok(None);
        }
        if !self.surface_configured {
            self.temporal.invalidate();
            self.configure_surface()?;
        }
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow().as_ref() {
            return Ok(Some(WindowFrame::Streamline(streamline.color().clone())));
        }

        use wgpu::CurrentSurfaceTexture::*;
        match self.surface.get_current_texture() {
            Success(output) => Ok(Some(WindowFrame::Surface(output, false))),
            Suboptimal(output) => Ok(Some(WindowFrame::Surface(output, true))),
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

    fn present(&mut self, output: WindowFrame) -> Result<bool> {
        self.window.pre_present_notify();
        match output {
            WindowFrame::Surface(output, suboptimal) => {
                output.present();
                if suboptimal {
                    self.surface_configured = false;
                }
                Ok(true)
            }
            #[cfg(windows)]
            WindowFrame::Streamline(_) => self
                .render
                .streamline
                .borrow_mut()
                .as_mut()
                .expect("initialized Streamline swapchain")
                .present(!self.has_screen_overlay() && self.window.fullscreen().is_some()),
        }
    }

    fn draw_normal(
        &mut self,
        frame: Frame<'_>,
        acquired: Option<WindowFrame>,
    ) -> Result<FrameStatus> {
        if self.render.needs_expanded_cube(frame) {
            return frame.with_cpu_visibility(|frame| self.draw_normal(frame, acquired));
        }
        self.render.validate_frame(frame)?;
        let Some(output) = (match acquired {
            Some(surface) => Some(surface),
            None => self.acquire_surface()?,
        }) else {
            return Ok(FrameStatus::Skipped);
        };
        self.render.prepare_passes(self.extent, frame)?;
        let view = output
            .texture()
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
        let viewport = frame.lighting.is_some()
            && self
                .render
                .device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        if viewport && let Some(timing) = &self.render.timing {
            timing.begin_interval(&mut encoder);
        }
        self.render
            .encode_target(&mut encoder, target, frame, None)?;
        if let Some(lighting) = frame.lighting {
            if let Some(timing) = &self.render.timing {
                timing.resolve_lighting_frame(&mut encoder, lighting, gpu_visibility, viewport);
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
        output.prepare_present(&mut encoder);
        let submission = self.render.submit_target(encoder, frame, false)?;
        if !self.present(output)? {
            return Ok(FrameStatus::Skipped);
        }
        let gpu_ns = if let Some(timing) = &self.render.timing {
            if let Some(lighting) = frame.lighting {
                let result = timing.read_lighting_frame(
                    &self.render.device,
                    submission,
                    lighting,
                    gpu_visibility,
                    viewport,
                )?;
                self.presented_lighting = Some(result);
                Some(
                    result.lighting_pass_ns.into_iter().sum::<f64>()
                        + result.visibility_compute_ns.unwrap_or_default(),
                )
            } else if gpu_visibility {
                let [cull, draw] = timing.read::<2>(&self.render.device, submission)?;
                Some(cull + draw)
            } else {
                let [draw] = timing.read::<1>(&self.render.device, submission)?;
                Some(draw)
            }
        } else {
            None
        };
        Ok(FrameStatus::Presented { gpu_ns })
    }

    fn draw_temporal(
        &mut self,
        frame: Frame<'_>,
        request: TemporalRequest<'_>,
    ) -> Result<(FrameStatus, Option<u8>)> {
        self.render.check_device()?;
        let Some(output) = self.acquire_surface()? else {
            self.temporal.invalidate();
            return Ok((FrameStatus::Skipped, None));
        };
        let extent = self.extent;
        #[cfg(windows)]
        let extent = self
            .render
            .upscale_input()
            .filter(|_| {
                !request.visualize_motion
                    && frame.lighting.is_some_and(|lighting| {
                        dlss::Camera::supports(
                            glam::Mat4::from_cols_array_2d(&lighting.uniforms.camera_matrix),
                            lighting.uniforms.eye,
                        )
                    })
            })
            .unwrap_or(extent);
        let Some(prepared) = self.temporal.prepare(&mut self.render, extent, request)? else {
            self.temporal.invalidate();
            return Ok((self.draw_normal(frame, Some(output))?, None));
        };
        let overlay = self.overlay.as_ref();
        let visibility = self.render.uses_visibility_compute(frame);
        #[cfg(windows)]
        let before_upscaling = self.render.upscale_evaluations();
        let (submission, samples) = gpu_errors(
            &self.render.device,
            "submitting wgpu surface temporal draw",
            || {
                let view = output.texture().create_view(&Default::default());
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
                output.prepare_present(&mut encoder);
                Ok::<_, anyhow::Error>((self.render.queue.submit([encoder.finish()]), samples))
            },
        )??;
        self.render.commit_frame(frame, true);
        self.temporal.commit();
        if !self.present(output)? {
            self.temporal.invalidate();
            return Ok((FrameStatus::Skipped, None));
        }
        #[cfg(windows)]
        {
            self.presented_upscaling = self.render.upscale_evaluations() != before_upscaling;
        }
        let gpu_ns = if let Some(timing) = &self.render.timing {
            if let Some(lighting) = frame.lighting {
                let result = timing.read_lighting_frame(
                    &self.render.device,
                    submission,
                    lighting,
                    visibility,
                    true,
                )?;
                self.presented_lighting = Some(result);
                result.viewport_ns
            } else {
                let [draw] = timing.read::<1>(&self.render.device, submission)?;
                Some(draw)
            }
        } else {
            None
        };
        Ok((FrameStatus::Presented { gpu_ns }, Some(samples)))
    }

    fn begin_render_latency(&self) -> Result<()> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow().as_ref() {
            streamline.begin_render()?;
        }
        Ok(())
    }
}

impl Renderer for WgpuRenderer {
    fn adapter_name(&self) -> &str {
        &self.render.adapter_name
    }

    fn anti_aliasing(&self) -> AntiAliasing {
        self.temporal.anti_aliasing(&self.render)
    }

    fn supports_msaa4x(&self) -> bool {
        attachments::negotiate(
            AntiAliasing::Msaa4x,
            &self.render.adapter,
            &self.render.device,
            self.render.color_format,
        ) == AntiAliasing::Msaa4x
    }

    fn upscaling_active(&self) -> bool {
        self.presented_upscaling
    }

    fn reflex_mode(&self) -> ReflexMode {
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow().as_ref() {
            return streamline.reflex_mode();
        }
        ReflexMode::Off
    }

    fn generated_frames(&self) -> Option<u64> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow().as_ref() {
            return streamline.generated_frames();
        }
        None
    }

    fn latency_message(&self) -> Option<u32> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow().as_ref() {
            return streamline.latency_message();
        }
        None
    }

    fn begin_latency_frame(&mut self, _input: LatencyInput) -> Result<()> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow().as_ref() {
            streamline.begin_frame(_input)?;
        }
        Ok(())
    }

    fn reflex_report(&self) -> Option<ReflexReport> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.streamline.borrow().as_ref() {
            return streamline.reflex_report();
        }
        None
    }

    fn driver_info(&self) -> Option<&str> {
        self.render.driver_info.as_deref()
    }

    fn presented_lighting_timings(&self) -> Option<PresentedLightingTimings> {
        self.presented_lighting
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
        self.presented_lighting = None;
        self.presented_upscaling = false;
        self.temporal.invalidate();
        self.begin_render_latency()?;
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
        self.presented_lighting = None;
        self.presented_upscaling = false;
        let Some(request) = TemporalTarget::request(&self.render, frame, input, continuous) else {
            return Ok((self.draw(frame)?, None));
        };
        self.begin_render_latency()?;
        zeph_profile::scope!("wgpu present temporal frame");
        let result = self.draw_temporal(frame, request);
        if result.is_err() {
            self.temporal.invalidate();
        }
        result
    }
}

fn new_instance(descriptor: wgpu::InstanceDescriptor, validation: bool) -> Result<wgpu::Instance> {
    new_instance_with_backends(descriptor, validation, platform_backends())
}

fn new_instance_with_backends(
    mut descriptor: wgpu::InstanceDescriptor,
    validation: bool,
    backends: wgpu::Backends,
) -> Result<wgpu::Instance> {
    descriptor.backends = backends.with_env();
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
    scoped_gpu_result(device, run).map_err(|error| anyhow::anyhow!("{operation}: {error}"))
}

fn scoped_gpu_result<T>(device: &wgpu::Device, run: impl FnOnce() -> T) -> Result<T, wgpu::Error> {
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = run();
    let validation = pollster::block_on(validation.pop());
    let memory = pollster::block_on(memory.pop());
    let internal = pollster::block_on(internal.pop());
    if let Some(error) = internal.or(validation).or(memory) {
        return Err(error);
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
