use std::{ffi::c_void, ptr::NonNull, time::Instant};

use anyhow::{Context, Result, ensure};
use windows::core::Interface;
use zeph_rhi::Extent;

use crate::{
    dlss::{self, Buffers, Inputs, native::Library},
    render::RenderDevice,
};

type Open = unsafe extern "C" fn(*const u16, *mut c_void, *mut c_void) -> *mut c_void;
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

struct Native {
    session: NonNull<c_void>,
    resize: Resize,
    dispatch: Dispatch,
    close: Close,
    _library: Library,
}

impl Native {
    fn new(render: &RenderDevice) -> Result<Self> {
        let device = unsafe { render.device.as_hal::<wgpu::hal::api::Dx12>() }
            .context("FSR requires wgpu Direct3D 12")?;
        let mut directory = std::env::current_exe().context("locate the player executable")?;
        directory.set_file_name("fidelityfx");
        let loader = directory.join("amd_fidelityfx_loader_dx12.dll");
        ensure!(
            loader.is_file() && directory.join("amd_fidelityfx_upscaler_dx12.dll").is_file(),
            "FidelityFX runtime missing from {}",
            directory.display()
        );
        let library = Library::open(&directory.join("zeph_fidelityfx.dll"))?;
        macro_rules! function {
            ($name:expr, $signature:ty) => {{
                let address = library.address($name)?;
                unsafe { std::mem::transmute::<*mut c_void, $signature>(address) }
            }};
        }
        let version = function!(c"zeph_fsr_abi", unsafe extern "C" fn() -> u32);
        ensure!(
            unsafe { version() } == 1,
            "unsupported FidelityFX bridge ABI"
        );
        let open = function!(c"zeph_fsr_open", Open);
        let resize = function!(c"zeph_fsr_resize", Resize);
        let dispatch = function!(c"zeph_fsr_dispatch", Dispatch);
        let close = function!(c"zeph_fsr_close", Close);
        let loader = dlss::native::wide(&loader);
        let session = NonNull::new(unsafe {
            open(
                loader.as_ptr(),
                device.raw_device().as_raw(),
                device.raw_queue().as_raw(),
            )
        })
        .context("initialize the FidelityFX runtime")?;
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
            "create FSR Quality resources for {}x{}",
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

pub(crate) struct Fsr {
    native: Native,
    convert: wgpu::RenderPipeline,
    output: Extent,
    buffers: Option<(Buffers, usize)>,
    evaluations: u32,
    previous: Option<Instant>,
}

impl Fsr {
    pub(crate) fn new(render: &RenderDevice, output: Extent) -> Result<Self> {
        let mut native = Native::new(render)?;
        let buffers = native.configure(render, output)?;
        Ok(Self {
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
                Ok(buffers) => Some(buffers),
                Err(error) => {
                    eprintln!("FSR temporarily unavailable after resize: {error:#}");
                    None
                }
            };
        }
        Ok(())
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
        let (buffers, _) = self.buffers.as_mut().context("missing FSR resources")?;
        buffers.prepare(&render.device, encoder, &self.convert, &inputs);
        let ready = std::mem::replace(
            encoder,
            render.device.create_command_encoder(&Default::default()),
        );
        render.queue.submit([ready.finish()]);

        // The shared Direct3D 12 queue orders the dispatch between wgpu submissions.
        let textures = buffers
            .textures(inputs.color)
            .map(|texture| unsafe { texture.as_hal::<wgpu::hal::api::Dx12>() }.unwrap());
        let [color, depth, motion, output] = textures
            .each_ref()
            .map(|texture| unsafe { texture.raw_resource() }.as_raw());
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
            "evaluate FSR frame"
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
        if let Some(fsr) = self.fsr.borrow().as_ref() {
            return fsr.input();
        }
        self.streamline
            .borrow()
            .as_ref()
            .and_then(dlss::Streamline::input)
    }

    pub(crate) fn upscale_output(&self) -> Option<Extent> {
        if let Some(fsr) = self.fsr.borrow().as_ref() {
            return fsr.input().map(|_| fsr.output());
        }
        self.streamline
            .borrow()
            .as_ref()
            .map(dlss::Streamline::output)
    }

    pub(crate) fn upscale_evaluations(&self) -> u32 {
        if let Some(fsr) = self.fsr.borrow().as_ref() {
            return fsr.evaluations();
        }
        self.streamline
            .borrow()
            .as_ref()
            .map_or(0, dlss::Streamline::evaluations)
    }

    pub(crate) fn upscale_hdr(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        inputs: Inputs<'_>,
    ) -> Result<wgpu::TextureView> {
        if let Some(fsr) = self.fsr.borrow_mut().as_mut() {
            return fsr.evaluate(self, encoder, inputs);
        }
        self.streamline
            .borrow_mut()
            .as_mut()
            .context("missing Streamline session")?
            .evaluate(self, encoder, inputs)
    }
}
