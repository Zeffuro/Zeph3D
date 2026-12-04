use std::time::Duration;

use anyhow::{Context, Result, ensure};
use windows::{Win32::Graphics::Direct3D12::ID3D12Resource, core::Interface};
use winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use zeph_rhi::{Extent, LatencyInput, ReflexMode, ReflexReport};

use crate::render::RenderDevice;

mod camera;
pub(crate) mod native;
pub(crate) mod vulkan;
pub(crate) use camera::Camera;
use native::Native;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum DlssMode {
    #[default]
    Quality = 0,
    Balanced = 1,
    Performance = 2,
}

impl DlssMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum DlssModel {
    #[default]
    Auto = 0,
    PresetJ = 1,
    PresetK = 2,
    PresetM = 3,
}

impl DlssModel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::PresetJ => "Preset J",
            Self::PresetK => "Preset K",
            Self::PresetM => "Preset M",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DlssSettings {
    pub mode: DlssMode,
    pub model: DlssModel,
    pub requested_percent: Option<u8>,
}

impl DlssSettings {
    pub(crate) fn report_extent(self, backend: &str, resize: bool, input: Extent, output: Extent) {
        let mode = self.mode.label();
        let reason = if resize { " resize" } else { "" };
        let model = if self.model == DlssModel::Auto {
            String::new()
        } else {
            format!(" (requested model {})", self.model.label())
        };
        eprintln!(
            "{backend} {mode}{reason}: {}x{} -> {}x{}{model}",
            input.width, input.height, output.width, output.height
        );
    }
}

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const MOTION: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const TEXTURE_INPUT: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

pub(crate) struct Streamline {
    native: Native,
    dlss: Option<Dlss>,
    settings: Option<DlssSettings>,
    output: Extent,
    color: wgpu::Texture,
    evaluations: u32,
}

pub(crate) struct Dlss {
    convert: wgpu::RenderPipeline,
    exposure: wgpu::Texture,
    buffers: Buffers,
}

impl Dlss {
    pub(crate) fn new(render: &RenderDevice, input: Extent, output: Extent) -> Self {
        Self {
            convert: convert_pipeline(&render.device),
            exposure: texture(
                &render.device,
                "DLSS authored exposure",
                Extent {
                    width: 1,
                    height: 1,
                },
                DEPTH,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            ),
            buffers: Buffers::new(render, input, output),
        }
    }

    fn prepare(
        &mut self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &Inputs<'_>,
    ) {
        self.buffers
            .prepare(&render.device, encoder, &self.convert, inputs);
        encoder.transition_resources(
            std::iter::empty(),
            std::iter::once(wgpu::TextureTransition {
                texture: &self.exposure,
                state: wgpu::TextureUses::RESOURCE,
                selector: None,
            }),
        );
        render.queue.write_texture(
            self.exposure.as_image_copy(),
            &inputs.exposure_ev.exp2().to_le_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: None,
                rows_per_image: None,
            },
            self.exposure.size(),
        );
    }
}

pub(crate) struct Inputs<'a> {
    pub color: &'a wgpu::Texture,
    pub depth: &'a wgpu::TextureView,
    pub motion: &'a wgpu::TextureView,
    pub decal_response: Option<&'a wgpu::Texture>,
    pub camera: &'a Camera,
    pub exposure_ev: f32,
}

pub(crate) struct Buffers {
    pub(crate) input: Extent,
    depth: wgpu::Texture,
    motion: wgpu::Texture,
    pub(crate) hdr: wgpu::Texture,
    hdr_initialized: bool,
}

impl Buffers {
    pub(crate) fn new(render: &RenderDevice, input: Extent, output: Extent) -> Self {
        let device = &render.device;
        Self {
            input,
            depth: texture(
                device,
                "Upscaler reverse depth",
                input,
                DEPTH,
                TEXTURE_INPUT,
            ),
            motion: texture(
                device,
                "Upscaler pixel motion",
                input,
                MOTION,
                TEXTURE_INPUT,
            ),
            hdr: texture(
                device,
                "Upscaled HDR output",
                output,
                wgpu::TextureFormat::Rgba16Float,
                TEXTURE_INPUT | wgpu::TextureUsages::STORAGE_BINDING,
            ),
            hdr_initialized: false,
        }
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        convert: &wgpu::RenderPipeline,
        inputs: &Inputs<'_>,
    ) {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Upscaler input views"),
            layout: &convert.get_bind_group_layout(0),
            entries: &[(0, inputs.depth), (1, inputs.motion)].map(|(binding, view)| {
                wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                }
            }),
        });
        if !self.hdr_initialized {
            let hdr = self.hdr.create_view(&Default::default());
            drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(store(&hdr))],
                ..Default::default()
            }));
            self.hdr_initialized = true;
        }
        {
            let depth = self.depth.create_view(&Default::default());
            let motion = self.motion.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(store(&depth)), Some(store(&motion))],
                ..Default::default()
            });
            pass.set_pipeline(convert);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.transition_resources(
            std::iter::empty(),
            [
                (inputs.color, wgpu::TextureUses::RESOURCE),
                (&self.depth, wgpu::TextureUses::RESOURCE),
                (&self.motion, wgpu::TextureUses::RESOURCE),
                (&self.hdr, wgpu::TextureUses::STORAGE_WRITE_ONLY),
            ]
            .map(|(texture, state)| wgpu::TextureTransition {
                texture,
                state,
                selector: None,
            })
            .into_iter(),
        );
    }

    pub(crate) fn textures<'a>(&'a self, color: &'a wgpu::Texture) -> [&'a wgpu::Texture; 4] {
        [color, &self.depth, &self.motion, &self.hdr]
    }
}

impl Streamline {
    pub(crate) fn new(
        render: &RenderDevice,
        window: &Window,
        output: Extent,
        settings: Option<DlssSettings>,
        reflex: ReflexMode,
        frame_generation: bool,
        identity: zeph_streamline::Identity,
    ) -> Result<Self> {
        let native_device = unsafe { render.device.as_hal::<wgpu::hal::api::Dx12>() }
            .context("Streamline requires the wgpu Direct3D 12 backend")?;
        ensure!(
            render.adapter.get_info().vendor == 0x10de,
            "Streamline requires an NVIDIA adapter"
        );
        let RawWindowHandle::Win32(handle) = window.window_handle()?.as_raw() else {
            anyhow::bail!("Streamline requires a Win32 player window");
        };
        let bgra = match render.color_format {
            wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Bgra8Unorm => true,
            wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Rgba8Unorm => false,
            _ => anyhow::bail!("Streamline requires an 8-bit RGBA or BGRA swapchain"),
        };
        ensure!(output.has_area(), "Streamline requires a nonempty output");
        let mut native = Native::open(settings, frame_generation, identity)?;
        let input = unsafe {
            native.attach(
                native_device.raw_device().as_raw(),
                native_device.raw_queue().as_raw(),
                handle.hwnd.get() as *mut _,
                bgra,
                output,
                reflex,
            )?
        };
        drop(native_device);

        let dlss = input.has_area().then(|| Dlss::new(render, input, output));
        Ok(Self {
            native,
            dlss,
            settings,
            output,
            color: presentation_texture(render, output),
            evaluations: 0,
        })
    }

    pub(crate) fn input(&self) -> Option<Extent> {
        self.dlss.as_ref().map(|dlss| dlss.buffers.input)
    }

    pub(crate) fn output(&self) -> Extent {
        self.output
    }

    pub(crate) fn evaluations(&self) -> u32 {
        self.evaluations
    }

    pub(crate) fn resize(&mut self, render: &RenderDevice, output: Extent) -> Result<()> {
        if self.output() != output {
            drain(&render.device)?;
            let input = self.native.resize(output)?;
            if let Some(dlss) = &mut self.dlss {
                dlss.buffers = Buffers::new(render, input, output);
            }
            self.color = presentation_texture(render, output);
            self.output = output;
            if let Some(settings) = self.settings.filter(|_| input.has_area()) {
                settings.report_extent("DLSS", true, input, output);
            }
        }
        Ok(())
    }

    pub(crate) fn color(&self) -> &wgpu::Texture {
        &self.color
    }

    pub(crate) fn present(&mut self, hudless: bool) -> Result<bool> {
        let color = unsafe { self.color.as_hal::<wgpu::hal::api::Dx12>() }
            .context("get the Direct3D 12 swapchain source")?;
        unsafe { self.native.present(color.raw_resource().as_raw(), hudless) }
    }

    pub(crate) fn generated_frames(&self) -> Option<u64> {
        self.native.generated_frames()
    }

    pub(crate) fn reflex_mode(&self) -> ReflexMode {
        self.native.reflex_mode()
    }

    pub(crate) fn latency_message(&self) -> Option<u32> {
        self.native.latency_message()
    }

    pub(crate) fn begin_frame(&self, input: LatencyInput) -> Result<()> {
        self.native.begin_frame(input)
    }

    pub(crate) fn begin_render(&self) -> Result<()> {
        self.native.begin_render()
    }

    pub(crate) fn reflex_report(&self) -> Option<ReflexReport> {
        self.native.reflex_report()
    }

    pub(crate) fn evaluate(
        &mut self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        inputs: Inputs<'_>,
    ) -> Result<wgpu::TextureView> {
        let device = &render.device;
        let dlss = self.dlss.as_mut().context("missing DLSS resources")?;
        dlss.prepare(render, encoder, &inputs);
        let buffers = &mut dlss.buffers;
        let ready = std::mem::replace(encoder, device.create_command_encoder(&Default::default()));
        render.queue.submit([ready.finish()]);

        let [color, depth, motion, hdr] = buffers.textures(inputs.color);
        let [color, depth, motion, hdr, exposure] =
            [color, depth, motion, hdr, &dlss.exposure].map(dx12_resource);
        let resources = [color?, depth?, motion?, hdr?, exposure?];
        unsafe {
            self.native
                .evaluate(resources.each_ref().map(Interface::as_raw), inputs.camera)?
        };
        self.evaluations = self.evaluations.wrapping_add(1);
        Ok(buffers.hdr.create_view(&Default::default()))
    }
}

pub(crate) fn dx12_resource(texture: &wgpu::Texture) -> Result<ID3D12Resource> {
    // Keep an owned reference without holding the HAL lock across another texture lookup.
    unsafe {
        texture
            .as_hal::<wgpu::hal::api::Dx12>()
            .map(|texture| texture.raw_resource().clone())
    }
    .context("get the Direct3D 12 upscaler resource")
}

fn presentation_texture(render: &RenderDevice, output: Extent) -> wgpu::Texture {
    texture(
        &render.device,
        "Streamline swapchain source",
        output,
        render.color_format,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    )
}

pub(crate) fn drain(device: &wgpu::Device) -> Result<()> {
    device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(8)),
    })?;
    Ok(())
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: Extent,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn store(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        resolve_target: None,
        depth_slice: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            store: wgpu::StoreOp::Store,
        },
    }
}

pub(crate) fn convert_pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Upscaler depth and motion preparation"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/dlss/inputs.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Upscaler inputs"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(DEPTH.into()), Some(MOTION.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}
