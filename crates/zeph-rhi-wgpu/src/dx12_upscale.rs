use std::{
    ffi::c_void,
    ptr::{NonNull, null_mut},
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use windows::core::Interface;
use zeph_rhi::Extent;

use crate::{
    dlss::{self, Buffers, Inputs, native::Library},
    render::RenderDevice,
};

type OpenFsr = unsafe extern "C" fn(*const u16, *mut c_void, *mut c_void) -> *mut c_void;
type OpenXess = unsafe extern "C" fn(*const u16, *mut c_void, *mut c_void, u32, u32) -> *mut c_void;
type Resize = unsafe extern "C" fn(*mut c_void, u32, u32, &mut u32, &mut u32, &mut i32) -> bool;
type Dispatch = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    &Frame,
) -> bool;
type DispatchResponse = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    &Frame,
) -> bool;
type Close = unsafe extern "C" fn(*mut c_void);

#[repr(C)]
struct Frame {
    jitter: [f32; 2],
    near_plane: f32,
    vertical_fov: f32,
    elapsed_ms: f32,
    reset: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum XessMode {
    #[default]
    Quality,
    Balanced,
    Performance,
}

impl XessMode {
    fn bridge_mode(self) -> u32 {
        match self {
            Self::Quality => 0,
            Self::Balanced => 1,
            Self::Performance => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Quality => "XeSS Quality",
            Self::Balanced => "XeSS Balanced",
            Self::Performance => "XeSS Performance",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Provider {
    Fsr,
    Xess {
        mode: XessMode,
        requested_percent: Option<u8>,
    },
}

impl Provider {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Fsr => "FSR Quality",
            Self::Xess { mode, .. } => mode.label(),
        }
    }
}

struct Native {
    session: NonNull<c_void>,
    resize: Resize,
    dispatch: Dispatch,
    dispatch_response: Option<DispatchResponse>,
    close: Close,
    _library: Library,
}

impl Native {
    fn new(render: &RenderDevice, provider: Provider, allow_response: bool) -> Result<Self> {
        let device = unsafe { render.device.as_hal::<wgpu::hal::api::Dx12>() }
            .context("native upscaling requires wgpu Direct3D 12")?;
        let mut directory = std::env::current_exe().context("locate the player executable")?;
        let (folder, bridge, loader) = match provider {
            Provider::Fsr => (
                "fidelityfx",
                "zeph_fidelityfx.dll",
                "amd_fidelityfx_loader_dx12.dll",
            ),
            Provider::Xess { .. } => ("xess", "zeph_xess.dll", "libxess.dll"),
        };
        directory.set_file_name(folder);
        let loader = directory.join(loader);
        ensure!(
            loader.is_file()
                && (!matches!(provider, Provider::Fsr)
                    || directory.join("amd_fidelityfx_upscaler_dx12.dll").is_file()),
            "{} runtime missing from {}",
            provider.label(),
            directory.display()
        );
        let library = Library::open(&directory.join(bridge))?;
        macro_rules! function {
            ($name:expr, $signature:ty, optional) => {{
                library.address($name).ok().map(|address| unsafe {
                    std::mem::transmute::<*mut c_void, $signature>(address)
                })
            }};
            ($name:expr, $signature:ty) => {{
                let address = library.address($name)?;
                unsafe { std::mem::transmute::<*mut c_void, $signature>(address) }
            }};
        }
        let (abi, resize, dispatch, close, expected) = match provider {
            Provider::Fsr => (
                c"zeph_fsr_abi",
                c"zeph_fsr_resize",
                c"zeph_fsr_dispatch",
                c"zeph_fsr_close",
                1,
            ),
            Provider::Xess { .. } => (
                c"zeph_xess_abi",
                c"zeph_xess_resize",
                c"zeph_xess_dispatch",
                c"zeph_xess_close",
                2,
            ),
        };
        let version = function!(abi, unsafe extern "C" fn() -> u32);
        ensure!(
            unsafe { version() } == expected,
            "unsupported {} bridge ABI",
            provider.label()
        );
        let resize = function!(resize, Resize);
        let dispatch = function!(dispatch, Dispatch);
        let close = function!(close, Close);
        let loader = dlss::native::wide(&loader);
        let device_ptr = device.raw_device().as_raw();
        let queue_ptr = device.raw_queue().as_raw();
        let mut dispatch_response = None;
        let session = match provider {
            Provider::Fsr => {
                let open = function!(c"zeph_fsr_open", OpenFsr);
                unsafe { open(loader.as_ptr(), device_ptr, queue_ptr) }
            }
            Provider::Xess {
                mode,
                requested_percent,
            } => {
                let open = function!(c"zeph_xess_open", OpenXess);
                let open_session = |open: OpenXess| unsafe {
                    open(
                        loader.as_ptr(),
                        device_ptr,
                        queue_ptr,
                        mode.bridge_mode(),
                        u32::from(requested_percent.unwrap_or(0)),
                    )
                };
                let mut session = null_mut();
                if allow_response
                    && let Some(open) = function!(c"zeph_xess_open_responsive", OpenXess, optional)
                    && let Some(dispatch) =
                        function!(c"zeph_xess_dispatch_responsive", DispatchResponse, optional)
                {
                    session = open_session(open);
                    if !session.is_null() {
                        dispatch_response = Some(dispatch);
                    }
                }
                if session.is_null() {
                    open_session(open)
                } else {
                    session
                }
            }
        };
        let session = NonNull::new(session)
            .with_context(|| format!("initialize the {} runtime", provider.label()))?;
        Ok(Self {
            session,
            resize,
            dispatch,
            dispatch_response,
            close,
            _library: library,
        })
    }

    fn configure(&mut self, render: &RenderDevice, output: Extent) -> Result<(Buffers, usize)> {
        let mut input = Extent {
            width: 0,
            height: 0,
        };
        let mut phases = 0;
        ensure!(
            unsafe {
                (self.resize)(
                    self.session.as_ptr(),
                    output.width,
                    output.height,
                    &mut input.width,
                    &mut input.height,
                    &mut phases,
                )
            } && input.has_area()
                && phases > 0,
            "create upscaling resources for {}x{}",
            output.width,
            output.height,
        );
        Ok((Buffers::new(render, input, output), phases as usize))
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe { (self.close)(self.session.as_ptr()) };
    }
}

pub(crate) struct Dx12Upscaler {
    provider: Provider,
    native: Native,
    convert: wgpu::RenderPipeline,
    output: Extent,
    buffers: Option<(Buffers, usize)>,
    active_mask: Option<wgpu::Texture>,
    zero_mask: Option<wgpu::Texture>,
    zero_response: bool,
    evaluations: u32,
    previous: Option<Instant>,
}

impl Dx12Upscaler {
    pub(crate) fn new(render: &RenderDevice, output: Extent, provider: Provider) -> Result<Self> {
        let mut native = Native::new(render, provider, true)?;
        let buffers = match native.configure(render, output) {
            Err(error) if native.dispatch_response.is_some() => {
                eprintln!("XeSS responsive initialization failed: {error:#}");
                drop(native);
                native = Native::new(render, provider, false)?;
                native.configure(render, output)?
            }
            result => result?,
        };
        Self::report_extent(provider, buffers.0.input, output);
        let zero_response = native.dispatch_response.is_some()
            && std::env::var_os("ZEPH_LOCAL_DECAL_RESPONSE_ZERO").is_some_and(|value| value == "1");
        if native.dispatch_response.is_some() {
            let mode = if zero_response { "zero" } else { "selective" };
            eprintln!("Decal response mode: {mode}");
        }
        Ok(Self {
            provider,
            native,
            convert: dlss::convert_pipeline(&render.device),
            output,
            buffers: Some(buffers),
            active_mask: None,
            zero_mask: None,
            zero_response,
            evaluations: 0,
            previous: None,
        })
    }

    pub(crate) fn resize(&mut self, render: &RenderDevice, output: Extent) -> Result<()> {
        if self.output != output {
            dlss::drain(&render.device)?;
            self.output = output;
            self.previous = None;
            self.buffers = match self.native.configure(render, output) {
                Ok(buffers) => {
                    self.active_mask = None;
                    self.zero_mask = None;
                    Self::report_extent(self.provider, buffers.0.input, output);
                    Some(buffers)
                }
                Err(error) => {
                    eprintln!(
                        "{} temporarily unavailable after resize: {error:#}",
                        self.provider.label()
                    );
                    None
                }
            };
        }
        Ok(())
    }

    fn report_extent(provider: Provider, input: Extent, output: Extent) {
        if matches!(provider, Provider::Xess { .. }) {
            eprintln!(
                "{}: {}x{} -> {}x{}",
                provider.label(),
                input.width,
                input.height,
                output.width,
                output.height
            );
        }
    }

    pub(crate) fn input(&self) -> Option<Extent> {
        self.buffers.as_ref().map(|(buffers, _)| buffers.input)
    }

    pub(crate) fn output(&self) -> Extent {
        self.output
    }

    pub(crate) fn evaluations(&self) -> u32 {
        self.evaluations
    }

    pub(crate) fn jitter(&self, phase: usize) -> Option<(usize, [f32; 2])> {
        self.buffers.as_ref().map(|(_, phases)| {
            let phase = phase % phases;
            (
                phase,
                [halton(phase + 1, 2) - 0.5, halton(phase + 1, 3) - 0.5],
            )
        })
    }

    pub(crate) fn evaluate(
        &mut self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        inputs: Inputs<'_>,
    ) -> Result<wgpu::TextureView> {
        let (buffers, _) = self
            .buffers
            .as_mut()
            .context("missing native upscaling resources")?;
        let active_mask = inputs
            .decal_response
            .filter(|_| self.native.dispatch_response.is_some());
        if active_mask.is_none()
            && self.native.dispatch_response.is_some()
            && self.zero_mask.is_none()
        {
            self.zero_mask = Some(zero_mask(&render.device, encoder, buffers.input));
        }
        let mask = active_mask.or(self.zero_mask.as_ref());
        if let Some(mask) = mask {
            encoder.transition_resources(
                std::iter::empty(),
                std::iter::once(wgpu::TextureTransition {
                    texture: mask,
                    state: wgpu::TextureUses::RESOURCE,
                    selector: None,
                }),
            );
        }
        buffers.prepare(&render.device, encoder, &self.convert, &inputs);
        let ready = std::mem::replace(
            encoder,
            render.device.create_command_encoder(&Default::default()),
        );
        render.queue.submit([ready.finish()]);
        // The wgpu submission follows prior native use of the retained mask.
        if let Some(mask) = active_mask
            && self.active_mask.as_ref() != Some(mask)
            && let Some(previous) = self.active_mask.replace(mask.clone())
        {
            render.queue.on_submitted_work_done(move || drop(previous));
        }

        // The shared Direct3D 12 queue orders the dispatch between wgpu submissions.
        let [color, depth, motion, output] =
            buffers.textures(inputs.color).map(dlss::dx12_resource);
        let textures = [color?, depth?, motion?, output?];
        let [color, depth, motion, output] = textures.each_ref().map(Interface::as_raw);
        let response = mask.map(dlss::dx12_resource).transpose()?;
        let response = response.as_ref().map_or_else(null_mut, Interface::as_raw);
        let now = Instant::now();
        let previous = self.previous.replace(now);
        let frame = Frame {
            jitter: inputs.camera.jitter,
            near_plane: inputs.camera.near_plane,
            vertical_fov: inputs.camera.fov,
            elapsed_ms: previous
                .map_or(1000.0 / 60.0, |time| (now - time).as_secs_f32() * 1000.0)
                .clamp(0.01, 1000.0),
            reset: inputs.camera.reset | u32::from(previous.is_none()),
        };
        let session = self.native.session.as_ptr();
        let evaluated = unsafe {
            if let Some(dispatch) = self.native.dispatch_response {
                dispatch(session, color, depth, motion, output, response, &frame)
            } else {
                (self.native.dispatch)(session, color, depth, motion, output, &frame)
            }
        };
        ensure!(evaluated, "evaluate {} frame", self.provider.label());
        self.evaluations = self.evaluations.wrapping_add(1);
        Ok(buffers.hdr.create_view(&Default::default()))
    }
}

fn zero_mask(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    input: Extent,
) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("XeSS zero responsive mask"),
        size: wgpu::Extent3d {
            width: input.width,
            height: input.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    }));
    texture
}

fn halton(mut index: usize, base: usize) -> f32 {
    let mut result = 0.0;
    let mut divisor = 1.0;
    while index != 0 {
        divisor *= base as f32;
        result += (index % base) as f32 / divisor;
        index /= base;
    }
    result
}

impl RenderDevice {
    pub(crate) fn supports_decal_response(&self) -> bool {
        self.native
            .dx12_upscaler
            .borrow()
            .as_ref()
            .is_some_and(|upscaler| {
                upscaler.native.dispatch_response.is_some() && upscaler.buffers.is_some()
            })
    }

    pub(crate) fn decal_response_uses_zero(&self) -> bool {
        self.native
            .dx12_upscaler
            .borrow()
            .as_ref()
            .is_some_and(|upscaler| upscaler.zero_response)
    }

    pub(crate) fn upscale_input(&self) -> Option<Extent> {
        if let Some(dlss) = self.native.vulkan_dlss.borrow().as_ref() {
            return Some(dlss.input());
        }
        if let Some(upscaler) = self.native.dx12_upscaler.borrow().as_ref() {
            return upscaler.input();
        }
        self.native
            .streamline
            .borrow()
            .as_ref()
            .and_then(dlss::Streamline::input)
    }

    pub(crate) fn upscale_output(&self) -> Option<Extent> {
        if let Some(dlss) = self.native.vulkan_dlss.borrow().as_ref() {
            return Some(dlss.output());
        }
        if let Some(upscaler) = self.native.dx12_upscaler.borrow().as_ref() {
            return upscaler.input().map(|_| upscaler.output());
        }
        self.native
            .streamline
            .borrow()
            .as_ref()
            .map(dlss::Streamline::output)
    }

    pub(crate) fn upscale_evaluations(&self) -> u32 {
        if let Some(dlss) = self.native.vulkan_dlss.borrow().as_ref() {
            return dlss.evaluations();
        }
        if let Some(upscaler) = self.native.dx12_upscaler.borrow().as_ref() {
            return upscaler.evaluations();
        }
        self.native
            .streamline
            .borrow()
            .as_ref()
            .map_or(0, dlss::Streamline::evaluations)
    }

    pub(crate) fn upscale_hdr(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        inputs: Inputs<'_>,
    ) -> Result<wgpu::TextureView> {
        if let Some(dlss) = self.native.vulkan_dlss.borrow_mut().as_mut() {
            return dlss.evaluate(self, encoder, inputs);
        }
        if let Some(upscaler) = self.native.dx12_upscaler.borrow_mut().as_mut() {
            return upscaler.evaluate(self, encoder, inputs);
        }
        self.native
            .streamline
            .borrow_mut()
            .as_mut()
            .context("missing Streamline session")?
            .evaluate(self, encoder, inputs)
    }
}
