use anyhow::Result;
use zeph_rhi::{Extent, FXAA_SHADER};

use crate::{attachments, gpu_errors};

pub(super) const USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

pub(crate) struct Fxaa {
    format: wgpu::TextureFormat,
    linear: wgpu::RenderPipeline,
    encoded: Option<wgpu::RenderPipeline>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    target: Option<Target>,
}

struct Target {
    extent: Extent,
    view: wgpu::TextureView,
    input: wgpu::BindGroup,
}

impl Fxaa {
    pub(super) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Result<Self> {
        gpu_errors(device, "creating wgpu FXAA resources", || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("FXAA shader"),
                source: wgpu::ShaderSource::Wgsl(FXAA_SHADER.into()),
            });
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("FXAA input layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("FXAA pipeline layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let create = |fragment| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("FXAA pipeline"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_fxaa"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fragment),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("FXAA linear clamp"),
                min_filter: wgpu::FilterMode::Linear,
                mag_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            Self {
                format,
                linear: create("fs_fxaa"),
                encoded: hdr_encodes_srgb(format).then(|| create("fs_fxaa_encoded")),
                layout,
                sampler,
                target: None,
            }
        })
    }

    pub(super) fn prepare(&mut self, device: &wgpu::Device, extent: Extent) -> Result<()> {
        if self
            .target
            .as_ref()
            .is_some_and(|target| target.extent == extent)
        {
            return Ok(());
        }
        self.target = Some(gpu_errors(device, "creating wgpu FXAA color", || {
            let view =
                attachments::attachment(device, "FXAA source", extent, self.format, 1, USAGE);
            let input = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FXAA input"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            Target {
                extent,
                view,
                input,
            }
        })?);
        Ok(())
    }

    pub(crate) fn source(&self) -> &wgpu::TextureView {
        &self
            .target
            .as_ref()
            .expect("prepared wgpu FXAA target")
            .view
    }

    pub(crate) fn encode<'a>(
        &self,
        encoder: &'a mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        hdr: bool,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> wgpu::RenderPass<'a> {
        let target = self.target.as_ref().expect("prepared wgpu FXAA target");
        let pipeline = if hdr {
            self.encoded.as_ref().unwrap_or(&self.linear)
        } else {
            &self.linear
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("FXAA"),
            color_attachments: &[Some(attachments::color_attachment(
                output,
                None,
                wgpu::Color::TRANSPARENT,
            ))],
            timestamp_writes,
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &target.input, &[]);
        pass.draw(0..3, 0..1);
        pass
    }
}

pub(super) fn hdr_encodes_srgb(format: wgpu::TextureFormat) -> bool {
    matches!(
        format,
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
    )
}
