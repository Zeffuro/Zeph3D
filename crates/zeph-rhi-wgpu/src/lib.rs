use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use winit::window::Window;
use zeph_rhi::ascii::Source as AsciiSource;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, FrameOutput, FrameStatus, LatencyInput, Options,
    OwnedTextureUpload, PresentedLightingTimings, ReflexMode, ReflexReport, Renderer, ScreenVertex,
    TemporalInput, TextureFormat, TextureHandle, TextureUpload,
};

mod ascii;
mod attachments;
mod buffer_queue;
#[cfg(windows)]
mod dlss;
#[cfg(windows)]
pub use dlss::{DlssMode, DlssModel, DlssSettings};
#[cfg(windows)]
mod dx12_upscale;
#[cfg(windows)]
pub use dx12_upscale::XessMode;
mod fxaa;
mod lighting;
mod memory_report;
mod offscreen;
pub mod radiance_3d;
mod render;
#[cfg(feature = "render-bench")]
pub mod render_bench;
mod screen_overlay;
mod temporal_target;
mod terrain;
mod texture;
mod texture_upload;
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
mod native_material_decals_test;
#[cfg(test)]
mod native_material_detail_test;
#[cfg(test)]
mod native_msaa_test;
#[cfg(test)]
mod native_radiance_2d_test;
#[cfg(test)]
mod native_screen_edges_test;
#[cfg(test)]
mod native_texture_test;

#[cfg(test)]
static NATIVE_GPU_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub use buffer_queue::WgpuBufferDevice;
pub use memory_report::{AllocatorMemory, BudgetSource, GpuMemoryReport, MemoryBudget, MemoryPool};
pub use offscreen::WgpuOffscreen;
use render::{FrameTarget, RenderDevice};
use temporal_target::TemporalTarget;
use texture_upload::TextureUploads;
use viewport::temporal::TemporalRequest;
pub use viewport::{
    PreparedWgpuViewport, TemporalSubmission, ViewportGpuSample, ViewportSubmission, WgpuViewport,
};
pub use visibility::{IndexedShadeSubmission, IndexedVisibility, VisibilityComputeLimit};
pub use visibility_probe::VisibilityMeasurement;

#[cfg(all(windows, target_arch = "x86_64"))]
pub fn dlss_options_runtime_available(vulkan: bool) -> bool {
    zeph_streamline::runtime_dir().is_ok_and(|runtime| {
        zeph_streamline::maybe_runtime(&runtime, true, false)
            && zeph_streamline::bridge_supports_dlss_options(
                &runtime.join(zeph_streamline::BRIDGE_NAME),
                vulkan,
            )
    })
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn dlss_options_runtime_available(_vulkan: bool) -> bool {
    false
}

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
    texture_uploads: TextureUploads,
    surface: Option<wgpu::Surface<'static>>,
    instance: wgpu::Instance,
    window: Arc<Window>,
    render: RenderDevice,
    config: wgpu::SurfaceConfiguration,
    immediate_supported: bool,
    extent: Extent,
    surface_configured: bool,
    depth: Option<(Extent, wgpu::TextureView)>,
    overlay: Option<screen_overlay::Overlay>,
    temporal: TemporalTarget,
    ascii: Option<ascii::AsciiPass>,
    presented_lighting: Option<PresentedLightingTimings>,
    presented_upscaling: bool,
    #[cfg(windows)]
    frame_generation_allowed: bool,
    #[cfg(windows)]
    generation_report: Option<(u64, Option<bool>)>,
}

#[cfg(windows)]
impl Drop for WgpuRenderer {
    fn drop(&mut self) {
        // Join before the native upscalers drain the queue they share with wgpu.
        let _ = self.texture_uploads.join_worker();
        self.render.visibility.join_affine_preparation();
        let vulkan_dlss = self.render.native.vulkan_dlss.get_mut().is_some();
        if vulkan_dlss {
            if let Err(error) = self.render.device.poll(wgpu::PollType::wait_indefinitely()) {
                eprintln!("Closing Vulkan DLSS: {error:#}");
            }
            drop(self.surface.take());
            drop(self.render.native.vulkan_dlss.get_mut().take());
        } else if self.render.native.streamline.get_mut().is_some()
            || self.render.native.dx12_upscaler.get_mut().is_some()
        {
            if let Err(error) = dlss::drain(&self.render.device) {
                eprintln!("Closing temporal upscaling: {error:#}");
            }
            drop(self.render.native.streamline.get_mut().take());
            drop(self.render.native.dx12_upscaler.get_mut().take());
        }
    }
}

impl WgpuRenderer {
    pub fn new(window: Arc<Window>, options: Options) -> Result<Self> {
        Self::open(window, options, None, platform_backends())
    }

    #[cfg(windows)]
    pub fn new_direct3d12(
        window: Arc<Window>,
        options: Options,
        ascii: Option<AsciiSource>,
    ) -> Result<Self> {
        ensure!(direct3d12_backend_allowed(), "Direct3D 12 is disabled");
        Self::open_exact_backends(window, options, ascii, wgpu::Backends::DX12)
    }

    #[cfg(windows)]
    pub fn new_with_streamline(
        window: Arc<Window>,
        options: Options,
        dlss: bool,
        reflex: ReflexMode,
        frame_generation: bool,
        identity: zeph_streamline::Identity,
    ) -> Result<Self> {
        Self::new_with_streamline_settings(
            window,
            options,
            dlss.then(DlssSettings::default),
            reflex,
            frame_generation,
            identity,
        )
    }

    #[cfg(windows)]
    pub fn new_with_streamline_settings(
        window: Arc<Window>,
        options: Options,
        dlss: Option<DlssSettings>,
        reflex: ReflexMode,
        frame_generation: bool,
        identity: zeph_streamline::Identity,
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
                    identity,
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
            dlss.unwrap_or_default()
                .report_extent("DLSS", false, input, streamline.output());
        }
        renderer.render.native.streamline.replace(Some(streamline));
        Ok(renderer)
    }

    #[cfg(windows)]
    pub fn dlss_enabled(&self) -> bool {
        self.render.native.vulkan_dlss.borrow().is_some()
            || self
                .render
                .native
                .streamline
                .borrow()
                .as_ref()
                .and_then(dlss::Streamline::input)
                .is_some()
    }

    #[cfg(windows)]
    pub fn new_with_vulkan_dlss(
        window: Arc<Window>,
        options: Options,
        identity: zeph_streamline::Identity,
    ) -> Result<Self> {
        Self::new_with_vulkan_dlss_settings(window, options, DlssSettings::default(), identity)
    }

    #[cfg(windows)]
    pub fn new_with_vulkan_dlss_settings(
        window: Arc<Window>,
        mut options: Options,
        settings: DlssSettings,
        identity: zeph_streamline::Identity,
    ) -> Result<Self> {
        // On startup failure, shut down Streamline before destroying its Vulkan device.
        let mut device_guard = None;
        let instance_guard;
        let mut native = dlss::vulkan::Native::open(identity, settings)?;
        let instance = native.instance(options.validation)?;
        instance_guard = instance.clone();
        options.anti_aliasing = AntiAliasing::Taa;
        let mut renderer = Self::open_instance(
            window,
            options,
            None,
            instance,
            |adapter| native.check_adapter(adapter),
            |device| device_guard = Some(device.clone()),
        )?;
        let input = native.dimensions(renderer.extent)?;
        let buffers = gpu_errors(&renderer.render.device, "opening Vulkan DLSS", || {
            dlss::Dlss::new(&renderer.render, input, renderer.extent)
        })?;
        let upscaler = dlss::vulkan::Upscaler::new(native, buffers, renderer.extent);
        renderer
            .render
            .native
            .vulkan_dlss
            .get_mut()
            .replace(upscaler);
        drop(device_guard);
        drop(instance_guard);
        settings.report_extent("Vulkan DLSS", false, input, renderer.extent);
        Ok(renderer)
    }

    #[cfg(windows)]
    pub fn new_with_fsr(window: Arc<Window>, options: Options) -> Result<Self> {
        let mut renderer = Self::open(window, options, None, wgpu::Backends::DX12)?;
        renderer.enable_fsr()?;
        Ok(renderer)
    }

    #[cfg(windows)]
    pub fn enable_fsr(&mut self) -> Result<()> {
        self.enable_dx12_upscaling(dx12_upscale::Provider::Fsr)
    }

    #[cfg(windows)]
    pub fn new_with_xess(
        window: Arc<Window>,
        options: Options,
        mode: XessMode,
        requested_percent: Option<u8>,
    ) -> Result<Self> {
        let mut renderer = Self::open(window, options, None, wgpu::Backends::DX12)?;
        renderer.enable_xess(mode, requested_percent)?;
        Ok(renderer)
    }

    #[cfg(windows)]
    pub fn enable_xess(&mut self, mode: XessMode, requested_percent: Option<u8>) -> Result<()> {
        self.enable_dx12_upscaling(dx12_upscale::Provider::Xess {
            mode,
            requested_percent,
        })
    }

    #[cfg(windows)]
    fn enable_dx12_upscaling(&mut self, provider: dx12_upscale::Provider) -> Result<()> {
        ensure!(
            !self.dlss_enabled() && self.render.native.dx12_upscaler.get_mut().is_none(),
            "The renderer already has a temporal upscaler"
        );
        let upscaler = gpu_errors(&self.render.device, provider.label(), || {
            dx12_upscale::Dx12Upscaler::new(&self.render, self.extent, provider)
        })??;
        self.render.requested_aa = AntiAliasing::Taa;
        self.render.rebuild_pipelines(self.config.format)?;
        self.render.native.dx12_upscaler.replace(Some(upscaler));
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
        Self::open(window, options, Some(source), platform_backends())
    }

    fn open(
        window: Arc<Window>,
        options: Options,
        ascii: Option<AsciiSource>,
        backends: wgpu::Backends,
    ) -> Result<Self> {
        Self::open_exact_backends(window, options, ascii, backends.with_env())
    }

    fn open_exact_backends(
        window: Arc<Window>,
        options: Options,
        ascii: Option<AsciiSource>,
        backends: wgpu::Backends,
    ) -> Result<Self> {
        ensure!(
            ascii.is_none() || options.anti_aliasing != AntiAliasing::Taa,
            "ASCII presentation does not use temporal jitter"
        );
        let instance = new_instance_with_backends(
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone())),
            options.validation,
            backends,
        )?;
        Self::open_instance(window, options, ascii, instance, |_| Ok(()), |_| {})
    }

    fn open_instance(
        window: Arc<Window>,
        options: Options,
        ascii: Option<AsciiSource>,
        instance: wgpu::Instance,
        validate_adapter: impl FnOnce(&wgpu::Adapter) -> Result<()>,
        device_created: impl FnOnce(&wgpu::Device),
    ) -> Result<Self> {
        let surface = instance
            .create_surface(window.clone())
            .context("creating wgpu window surface")?;
        let adapter = request_adapter(&instance, Some(&surface))
            .context("requesting a wgpu adapter compatible with the window")?;
        validate_adapter(&adapter)?;
        let (config, immediate_supported) = surface_config(&surface, &adapter)?;
        let render = RenderDevice::new_observed(
            adapter,
            config.format,
            options,
            ascii.is_some(),
            device_created,
        )?;
        let ascii = ascii
            .map(|source| ascii::AsciiPass::new(&render, source))
            .transpose()?;
        let size = window.inner_size();

        Ok(Self {
            texture_uploads: TextureUploads::default(),
            surface: Some(surface),
            instance,
            window,
            render,
            config,
            immediate_supported,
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
            #[cfg(windows)]
            frame_generation_allowed: true,
            #[cfg(windows)]
            generation_report: None,
        })
    }

    fn configure_surface(&mut self) -> Result<()> {
        // Surface configuration requires the queue to stay idle.
        let _submission = self.texture_uploads.lock_submission();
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
        if let Some(upscaler) = self.render.native.dx12_upscaler.borrow_mut().as_mut() {
            upscaler.resize(&self.render, self.extent)?;
        }
        #[cfg(windows)]
        if let Some(streamline) = self.render.native.streamline.borrow_mut().as_mut() {
            streamline.resize(&self.render, self.extent)?;
            self.surface_configured = true;
            return Ok(());
        }
        #[cfg(windows)]
        if let Some(dlss) = self.render.native.vulkan_dlss.borrow_mut().as_mut() {
            dlss.resize(&self.render, self.extent)?;
        }
        self.surface
            .as_ref()
            .expect("active window surface")
            .configure(&self.render.device, &self.config);
        self.surface_configured = true;
        Ok(())
    }

    fn recreate_surface(&mut self) -> Result<()> {
        self.render.check_device()?;
        let surface = self
            .instance
            .create_surface(self.window.clone())
            .context("recreating lost wgpu window surface")?;
        let (mut config, immediate_supported) = surface_config(&surface, &self.render.adapter)?;
        if immediate_supported {
            config.present_mode = self.config.present_mode;
        }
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
        self.surface = Some(surface);
        self.config = config;
        self.immediate_supported = immediate_supported;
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
        if let Some(streamline) = self.render.native.streamline.borrow().as_ref() {
            return Ok(Some(WindowFrame::Streamline(streamline.color().clone())));
        }

        use wgpu::CurrentSurfaceTexture::*;
        match self
            .surface
            .as_ref()
            .expect("active window surface")
            .get_current_texture()
        {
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
            WindowFrame::Streamline(_) => {
                let allow_generation = self.frame_generation_allowed
                    && !self.has_screen_overlay()
                    && self.window.fullscreen().is_some();
                let mut streamline = self.render.native.streamline.borrow_mut();
                let streamline = streamline
                    .as_mut()
                    .expect("initialized Streamline swapchain");
                let presented = streamline.present(allow_generation)?;
                if presented && let Some(frames) = streamline.generated_frames() {
                    let (previous, last_generation) = self.generation_report.unwrap_or_default();
                    let last_generation = if allow_generation {
                        Some(frames > previous)
                    } else {
                        last_generation
                    };
                    self.generation_report = Some((frames, last_generation));
                }
                Ok(presented)
            }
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
        let mut mark = self
            .render
            .timing
            .as_ref()
            .map(|_| std::time::Instant::now());
        let mut lap = || {
            mark.as_mut().map_or(0, |previous| {
                let now = std::time::Instant::now();
                let elapsed = now.duration_since(*previous);
                *previous = now;
                elapsed.as_nanos() as u64
            })
        };
        let Some(output) = (match acquired {
            Some(surface) => Some(surface),
            None => self.acquire_surface()?,
        }) else {
            return Ok(FrameStatus::Skipped);
        };
        let acquire_ns = lap();
        self.render
            .prepare_passes(self.extent, frame, FrameOutput::Surface)?;
        let prepare_ns = lap();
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
        let mut shade = None;
        self.render.encode_target(
            &mut encoder,
            target,
            frame,
            None,
            self.render.timing.is_some().then_some(&mut shade),
        )?;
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
        let encode_ns = lap();
        let submission = self.render.submit_target(encoder, frame, false)?;
        let submit_ns = lap();
        if !self.present(output)? {
            return Ok(FrameStatus::Skipped);
        }
        let present_ns = lap();
        let gpu_ns = if let Some(timing) = &self.render.timing {
            if let Some(lighting) = frame.lighting {
                let mut result = timing.read_lighting_frame(
                    &self.render.device,
                    submission,
                    lighting,
                    gpu_visibility,
                    viewport,
                )?;
                result.surface_cpu = Some(zeph_rhi::SurfaceCpuTimings {
                    acquire_ns,
                    prepare_ns,
                    encode_ns,
                    submit_ns,
                    present_ns,
                    timestamp_completion_ns: lap(),
                });
                result.indexed_visibility = self.render.indexed_visibility(frame, shade);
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
        if let Some(streamline) = self.render.native.streamline.borrow().as_ref() {
            streamline.begin_render()?;
        }
        Ok(())
    }
}

pub fn streamline_runtime_available(dlss: bool, frame_generation: bool) -> bool {
    cfg!(all(windows, target_arch = "x86_64"))
        && zeph_streamline::runtime_dir().is_ok_and(|directory| {
            zeph_streamline::maybe_runtime(&directory, dlss, frame_generation)
        })
}

pub const STREAMLINE_BRIDGE_ABI: u32 = zeph_streamline::BRIDGE_ABI;

impl Renderer for WgpuRenderer {
    fn adapter_name(&self) -> &str {
        &self.render.adapter_name
    }

    fn vsync_enabled(&self) -> bool {
        self.config.present_mode != wgpu::PresentMode::Immediate
    }

    fn vsync_off_unavailable(&self) -> Option<&'static str> {
        #[cfg(windows)]
        if self.render.native.streamline.borrow().is_some() {
            return Some("Streamline requires VSync");
        }
        (!self.immediate_supported).then_some("Immediate presentation unavailable")
    }

    fn set_vsync(&mut self, enabled: bool) {
        let mode = if enabled || self.vsync_off_unavailable().is_some() {
            wgpu::PresentMode::Fifo
        } else {
            wgpu::PresentMode::Immediate
        };
        if self.config.present_mode != mode {
            self.config.present_mode = mode;
            self.surface_configured = false;
        }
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
        if let Some(streamline) = self.render.native.streamline.borrow().as_ref() {
            return streamline.reflex_mode();
        }
        ReflexMode::Off
    }

    fn generated_frames(&self) -> Option<u64> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.native.streamline.borrow().as_ref() {
            return streamline.generated_frames();
        }
        None
    }

    #[cfg(windows)]
    fn set_frame_generation_allowed(&mut self, allowed: bool) {
        self.frame_generation_allowed = allowed;
    }

    #[cfg(windows)]
    fn last_gameplay_frame_generated(&self) -> Option<bool> {
        self.generation_report.and_then(|(_, generated)| generated)
    }

    fn latency_message(&self) -> Option<u32> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.native.streamline.borrow().as_ref() {
            return streamline.latency_message();
        }
        None
    }

    fn begin_latency_frame(&mut self, _input: LatencyInput) -> Result<()> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.native.streamline.borrow().as_ref() {
            streamline.begin_frame(_input)?;
        }
        Ok(())
    }

    fn reflex_report(&self) -> Option<ReflexReport> {
        #[cfg(windows)]
        if let Some(streamline) = self.render.native.streamline.borrow().as_ref() {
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

    fn begin_texture_upload(&mut self, upload: OwnedTextureUpload) -> Result<()> {
        self.texture_uploads.begin(&self.render, upload)
    }

    fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        self.texture_uploads.poll(&mut self.render)
    }

    fn discard_texture_upload(&mut self) -> Result<()> {
        self.texture_uploads.discard(&self.render)
    }

    fn wait_for_texture_work(&mut self) -> Result<()> {
        texture_upload::wait_for_texture_work(&self.render)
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
    new_instance_with_backends(descriptor, validation, platform_backends().with_env())
}

fn new_instance_with_backends(
    mut descriptor: wgpu::InstanceDescriptor,
    validation: bool,
    backends: wgpu::Backends,
) -> Result<wgpu::Instance> {
    descriptor.backends = backends;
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

pub fn direct3d12_backend_allowed() -> bool {
    cfg!(windows)
        && wgpu::Backends::DX12
            .with_env()
            .contains(wgpu::Backends::DX12)
}

pub fn vulkan_backend_allowed() -> bool {
    wgpu::Backends::VULKAN
        .with_env()
        .contains(wgpu::Backends::VULKAN)
}

pub fn vulkan_dlss_runtime_available() -> bool {
    cfg!(windows)
        && zeph_streamline::runtime_dir().is_ok_and(|directory| {
            zeph_streamline::maybe_runtime(&directory, true, false)
                && zeph_streamline::bridge_supports_vulkan(
                    &directory.join(zeph_streamline::BRIDGE_NAME),
                )
        })
}

fn request_adapter(
    instance: &wgpu::Instance,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    let power_preference =
        wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance);
    let force_fallback_adapter = std::env::var("ZEPH_WGPU_SOFTWARE_ADAPTER").as_deref() == Ok("1");
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference,
        force_fallback_adapter,
        compatible_surface,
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
) -> Result<(wgpu::SurfaceConfiguration, bool)> {
    let capabilities = surface.get_capabilities(adapter);
    let format = capabilities
        .formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| capabilities.formats.first().copied())
        .context("wgpu adapter exposes no presentation formats for the window")?;

    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: 0,
        height: 0,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: Vec::new(),
    };
    let immediate_supported = capabilities
        .present_modes
        .contains(&wgpu::PresentMode::Immediate);
    Ok((config, immediate_supported))
}
