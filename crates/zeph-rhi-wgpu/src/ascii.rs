use anyhow::Result;
use wgpu::util::DeviceExt;
use zeph_rhi::{Extent, Frame, FrameOutput, FrameStatus, ascii, graph::CompiledGraph};

use crate::{
    WgpuRenderer, attachments,
    fxaa::hdr_encodes_srgb,
    gpu_errors,
    render::{FrameTarget, Pipelines, RenderDevice},
    visibility::IndexedShadeSubmission,
};

pub(super) struct AsciiPass {
    source: ascii::Source,
    pipeline: wgpu::RenderPipeline,
    encoded_hdr: Option<wgpu::RenderPipeline>,
    layout: wgpu::BindGroupLayout,
    glyphs: wgpu::Buffer,
    target: Option<Target>,
    raster_overlay: Option<Pipelines>,
}

struct Target {
    extent: Extent,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    input: wgpu::BindGroup,
}

#[derive(Clone, Copy)]
pub(crate) struct AsciiResolve<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    input: &'a wgpu::BindGroup,
    output: &'a wgpu::TextureView,
    pub(crate) raster_overlay: Option<&'a Pipelines>,
}

impl AsciiPass {
    pub(super) fn new(render: &RenderDevice, source: ascii::Source) -> Result<Self> {
        let device = &render.device;
        let format = render.color_format;
        let depth = source == ascii::Source::Depth;
        let multisampled = attachments::sample_count(render.anti_aliasing) > 1;
        let binding = if multisampled { 3 } else { 2 };
        gpu_errors(device, "creating ASCII glyph resolve", || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ASCII glyph resolve"),
                source: wgpu::ShaderSource::Wgsl(ascii::SHADER.into()),
            });
            let mut entries = vec![
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ];
            if depth {
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                    count: None,
                });
            }
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ASCII glyph input layout"),
                entries: &entries,
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ASCII glyph pipeline layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let create = |entry| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ASCII glyph resolve"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_glyphs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &[Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
            let rows = source.glyph_uniform();
            let glyphs = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ASCII glyph rows"),
                contents: bytemuck::cast_slice(&rows),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let [srgb, unorm, encoded] = match (source, multisampled) {
                (ascii::Source::Depth, true) => [
                    "fs_depth_msaa_srgb",
                    "fs_depth_msaa_unorm",
                    "fs_depth_msaa_encoded",
                ],
                (ascii::Source::Depth, false) => {
                    ["fs_depth_srgb", "fs_depth_unorm", "fs_depth_encoded"]
                }
                (ascii::Source::Color, _) => {
                    ["fs_glyphs_srgb", "fs_glyphs_unorm", "fs_glyphs_encoded"]
                }
                (ascii::Source::Contour, _) => {
                    ["fs_contour_srgb", "fs_contour_unorm", "fs_contour_encoded"]
                }
            };
            Self {
                source,
                pipeline: create(if format.is_srgb() { srgb } else { unorm }),
                encoded_hdr: hdr_encodes_srgb(format).then(|| create(encoded)),
                layout,
                glyphs,
                target: None,
                raster_overlay: None,
            }
        })
    }

    pub(super) fn source(&self) -> ascii::Source {
        self.source
    }

    pub(super) fn prepare(
        &mut self,
        render: &mut RenderDevice,
        extent: Extent,
        frame: Frame<'_>,
        destination: FrameOutput,
    ) -> Result<()> {
        let extent = self.source.grid(extent);
        render.prepare_offscreen(extent, frame, destination.ascii(self.source))?;
        if self.raster_overlay.is_none()
            && frame.lighting.is_none()
            && frame
                .stream_draws()
                .iter()
                .any(|draw| draw.is_screen_overlay())
        {
            self.raster_overlay = Some(gpu_errors(
                &render.device,
                "creating wgpu ASCII overlay pipelines",
                || {
                    Pipelines::new_overlay(
                        &render.device,
                        render.color_format,
                        render.textures.layout(),
                        None,
                    )
                },
            )?);
        }
        if self
            .target
            .as_ref()
            .is_some_and(|target| target.extent == extent)
        {
            return Ok(());
        }
        let device = &render.device;
        self.target = Some(gpu_errors(device, "creating ASCII cell targets", || {
            let color = attachments::attachment(
                device,
                "ASCII cell color",
                extent,
                render.color_format,
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let sampled = self.source == ascii::Source::Depth;
            let depth = render.create_depth_target(extent, sampled);
            let mut entries = vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.glyphs.as_entire_binding(),
                },
            ];
            if sampled {
                entries.push(wgpu::BindGroupEntry {
                    binding: if depth.texture().sample_count() > 1 {
                        3
                    } else {
                        2
                    },
                    resource: wgpu::BindingResource::TextureView(&depth),
                });
            }
            let input = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ASCII glyph inputs"),
                layout: &self.layout,
                entries: &entries,
            });
            Target {
                extent,
                color,
                depth,
                input,
            }
        })?);
        Ok(())
    }

    pub(super) fn encode(
        &self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        frame: Frame<'_>,
        destination: FrameOutput,
        shade_submission: Option<&mut Option<IndexedShadeSubmission>>,
    ) -> Result<Option<&'static CompiledGraph>> {
        let target = self.target.as_ref().expect("prepared ASCII cell targets");
        let pipeline = match (&self.encoded_hdr, frame.lighting) {
            (Some(pipeline), Some(_)) => pipeline,
            _ => &self.pipeline,
        };
        render.encode_target(
            encoder,
            FrameTarget {
                color: &target.color,
                depth: &target.depth,
                destination: destination.ascii(self.source),
                ascii: Some(AsciiResolve {
                    pipeline,
                    input: &target.input,
                    output,
                    raster_overlay: self.raster_overlay.as_ref(),
                }),
            },
            frame,
            None,
            shade_submission,
        )
    }
}

impl AsciiResolve<'_> {
    pub(crate) fn encode(self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ASCII glyph resolve"),
            color_attachments: &[Some(attachments::color_attachment(
                self.output,
                None,
                wgpu::Color::BLACK,
            ))],
            ..Default::default()
        });
        pass.set_pipeline(self.pipeline);
        pass.set_bind_group(0, self.input, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(crate) fn begin_overlay(self, encoder: &mut wgpu::CommandEncoder) -> wgpu::RenderPass<'_> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ASCII screen overlays"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: self.output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        })
    }
}

impl WgpuRenderer {
    pub(super) fn draw_ascii(&mut self, frame: Frame<'_>) -> Result<FrameStatus> {
        if self.render.needs_expanded_cube(frame) {
            return frame.with_cpu_visibility(|frame| self.draw_ascii(frame));
        }
        let Some(output) = self.acquire_surface()? else {
            return Ok(FrameStatus::Skipped);
        };
        let ascii = self.ascii.as_mut().expect("ASCII presentation enabled");
        let render = &mut self.render;
        ascii.prepare(render, self.extent, frame, FrameOutput::Surface)?;
        let view = output.texture().create_view(&Default::default());
        let mut encoder = render
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ASCII presentation commands"),
            });
        if let Some(timing) = &render.timing {
            timing.begin_interval(&mut encoder);
        }
        ascii.encode(
            render,
            &mut encoder,
            &view,
            frame,
            FrameOutput::Surface,
            None,
        )?;
        if let Some(timing) = &render.timing {
            timing.end_interval(&mut encoder);
        }
        Self::encode_overlay(self.overlay.as_ref(), &mut encoder, &view);
        output.prepare_present(&mut encoder);
        let submission = self.render.submit_target(encoder, frame, false)?;
        if !self.present(output)? {
            return Ok(FrameStatus::Skipped);
        }
        let gpu_ns = self
            .render
            .timing
            .as_ref()
            .map(|timing| {
                timing
                    .read::<1>(&self.render.device, submission)
                    .map(|[ns]| ns)
            })
            .transpose()?;
        Ok(FrameStatus::Presented { gpu_ns })
    }
}
