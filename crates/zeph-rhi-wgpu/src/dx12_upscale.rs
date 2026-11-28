use std::{ffi::c_void, ptr::NonNull, time::Instant};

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
    close: Close,
    _library: Library,
}

impl Native {
    fn new(render: &RenderDevice, provider: Provider) -> Result<Self> {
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
                unsafe {
                    open(
                        loader.as_ptr(),
                        device_ptr,
                        queue_ptr,
                        mode.bridge_mode(),
                        u32::from(requested_percent.unwrap_or(0)),
                    )
                }
            }
        };
        let session = NonNull::new(session)
            .with_context(|| format!("initialize the {} runtime", provider.label()))?;
        Ok(Self {
            session,
            resize,
            dispatch,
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
    evaluations: u32,
    previous: Option<Instant>,
}

impl Dx12Upscaler {
    pub(crate) fn new(render: &RenderDevice, output: Extent, provider: Provider) -> Result<Self> {
        let mut native = Native::new(render, provider)?;
        let buffers = native.configure(render, output)?;
        Self::report_extent(provider, buffers.0.input, output);
        Ok(Self {
            provider,
            native,
            convert: dlss::convert_pipeline(&render.device),
            output,
            buffers: Some(buffers),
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
        buffers.prepare(&render.device, encoder, &self.convert, &inputs);
        let ready = std::mem::replace(
            encoder,
            render.device.create_command_encoder(&Default::default()),
        );
        render.queue.submit([ready.finish()]);

        // The shared Direct3D 12 queue orders the dispatch between wgpu submissions.
        let [color, depth, motion, output] =
            buffers.textures(inputs.color).map(dlss::dx12_resource);
        let textures = [color?, depth?, motion?, output?];
        let [color, depth, motion, output] = textures.each_ref().map(Interface::as_raw);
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
        ensure!(
            unsafe {
                (self.native.dispatch)(
                    self.native.session.as_ptr(),
                    color,
                    depth,
                    motion,
                    output,
                    &frame,
                )
            },
            "evaluate {} frame",
            self.provider.label()
        );
        self.evaluations = self.evaluations.wrapping_add(1);
        Ok(buffers.hdr.create_view(&Default::default()))
    }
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
