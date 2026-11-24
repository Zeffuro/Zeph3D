use anyhow::Result;
use zeph_rhi::{Extent, INDEXED_OIT_RESOLVE_MSAA_WGSL, INDEXED_OIT_RESOLVE_WGSL};

use crate::{
    attachments::{attachment, color_attachment, supports_format},
    gpu_errors,
};

const ACCUMULATION: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const OPTICAL_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
const SAMPLED_ATTACHMENT: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

pub(super) fn supported(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    opaque: wgpu::TextureFormat,
    samples: u32,
) -> bool {
    let limits = device.limits();
    let supports = |format, blend: bool| {
        supports_format(adapter, device, format, |features| {
            features.allowed_usages.contains(SAMPLED_ATTACHMENT)
                && features.flags.sample_count_supported(samples)
                && (!blend
                    || features
                        .flags
                        .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE))
        })
    };
    limits.max_color_attachments >= 2
        && limits.max_color_attachment_bytes_per_sample
            >= ACCUMULATION.target_pixel_byte_cost().unwrap()
                + OPTICAL_DEPTH.target_pixel_byte_cost().unwrap()
        && matches!(
            opaque.sample_type(None, Some(device.features())),
            Some(wgpu::TextureSampleType::Float { .. })
        )
        && supports(opaque, false)
        && supports(ACCUMULATION, true)
        && supports(OPTICAL_DEPTH, true)
}

pub(super) const COLOR_TARGETS: [Option<wgpu::ColorTargetState>; 2] =
    [Some(additive(ACCUMULATION)), Some(additive(OPTICAL_DEPTH))];

const fn additive(format: wgpu::TextureFormat) -> wgpu::ColorTargetState {
    let component = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::ColorTargetState {
        format,
        blend: Some(wgpu::BlendState {
            color: component,
            alpha: component,
        }),
        write_mask: wgpu::ColorWrites::ALL,
    }
}

#[derive(Default)]
pub(super) struct WeightedPasses {
    resolve: Option<ResolvePipeline>,
    targets: Option<Targets>,
}

struct ResolvePipeline {
    format: wgpu::TextureFormat,
    samples: u32,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

pub(super) struct Targets {
    extent: Extent,
    opaque: wgpu::TextureView,
    accumulation: wgpu::TextureView,
    optical_depth: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    bytes: u64,
}

impl WeightedPasses {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        extent: Extent,
        format: wgpu::TextureFormat,
        samples: u32,
        active: bool,
    ) -> Result<()> {
        if !active {
            self.targets = None;
            return Ok(());
        }
        if self
            .resolve
            .as_ref()
            .is_none_or(|resolve| resolve.format != format || resolve.samples != samples)
        {
            let resolve = gpu_errors(device, "creating weighted transparency resolve", || {
                ResolvePipeline::new(device, format, samples)
            })?;
            self.targets = None;
            self.resolve = Some(resolve);
        }
        if self
            .targets
            .as_ref()
            .is_none_or(|targets| targets.extent != extent)
        {
            let resolve = self.resolve.as_ref().unwrap();
            self.targets = Some(gpu_errors(
                device,
                "creating weighted transparency targets",
                || Targets::new(device, extent, resolve),
            )?);
        }
        Ok(())
    }

    pub(super) fn targets(&self) -> Option<&Targets> {
        self.targets.as_ref()
    }
}

impl ResolvePipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Self {
        let multisampled = samples > 1;
        let source = if multisampled {
            INDEXED_OIT_RESOLVE_MSAA_WGSL
        } else {
            INDEXED_OIT_RESOLVE_WGSL
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Weighted transparency resolve shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let entries = [0, 1, 2].map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Weighted transparency resolve textures"),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Weighted transparency resolve layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Weighted transparency resolve"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_oit_resolve"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_oit_resolve"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            format,
            samples,
            pipeline,
            layout,
        }
    }
}

impl Targets {
    fn new(device: &wgpu::Device, extent: Extent, resolve: &ResolvePipeline) -> Self {
        let target = |label, format| {
            attachment(
                device,
                label,
                extent,
                format,
                resolve.samples,
                SAMPLED_ATTACHMENT,
            )
        };
        let opaque = target("Weighted transparency opaque color", resolve.format);
        let accumulation = target("Weighted transparency accumulation", ACCUMULATION);
        let optical_depth = target("Weighted transparency optical depth", OPTICAL_DEPTH);
        let entries =
            [(0, &opaque), (1, &accumulation), (2, &optical_depth)].map(|(binding, view)| {
                wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                }
            });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Weighted transparency resolve bindings"),
            layout: &resolve.layout,
            entries: &entries,
        });
        let texel_bytes = [resolve.format, ACCUMULATION, OPTICAL_DEPTH]
            .map(|format| format.block_copy_size(None).unwrap_or_default())
            .into_iter()
            .sum::<u32>();
        let bytes = u64::from(extent.width)
            * u64::from(extent.height)
            * u64::from(resolve.samples)
            * u64::from(texel_bytes);
        Self {
            extent,
            opaque,
            accumulation,
            optical_depth,
            bind_group,
            pipeline: resolve.pipeline.clone(),
            bytes,
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(super) fn opaque_attachment(
        &self,
        clear: wgpu::Color,
    ) -> wgpu::RenderPassColorAttachment<'_> {
        color_attachment(&self.opaque, None, clear)
    }

    pub(super) fn opaque_view(&self) -> &wgpu::TextureView {
        &self.opaque
    }

    pub(crate) fn accumulate(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        preserve_depth: bool,
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Weighted transparency accumulation"),
            color_attachments: &[
                Some(color_attachment(
                    &self.accumulation,
                    None,
                    wgpu::Color::TRANSPARENT,
                )),
                Some(color_attachment(
                    &self.optical_depth,
                    None,
                    wgpu::Color::TRANSPARENT,
                )),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                // Vulkan render-pass stores touch the attachment even when depth writes are disabled.
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: if preserve_depth {
                        wgpu::StoreOp::Store
                    } else {
                        wgpu::StoreOp::Discard
                    },
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        draw(&mut pass);
    }

    pub(crate) fn resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Weighted transparency resolve"),
            color_attachments: &[Some(color_attachment(
                output,
                None,
                wgpu::Color::TRANSPARENT,
            ))],
            timestamp_writes,
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
