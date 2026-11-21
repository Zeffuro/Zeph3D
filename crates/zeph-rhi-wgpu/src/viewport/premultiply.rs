use anyhow::Result;
use zeph_rhi::{Extent, Frame};

use crate::gpu_errors;

use super::{ColorViews, DISPLAY_FORMAT};

pub(super) fn required(frame: Frame<'_>) -> bool {
    if frame.lighting.is_some() {
        return false;
    }
    if frame.clear[3] != 1.0 {
        return true;
    }
    if let Some(visibility) = frame.visibility {
        return visibility
            .instances
            .iter()
            .any(|instance| instance.color[3] != 1.0);
    }
    frame
        .draws
        .iter()
        .filter(|draw| draw.texture.is_none())
        .any(|draw| {
            let start = draw.first_vertex as usize;
            let end = start + draw.vertex_count as usize;
            frame.vertices[start..end]
                .iter()
                .any(|vertex| vertex.color[3] != 1.0)
        })
}

pub(super) fn pipeline(device: &wgpu::Device) -> Result<wgpu::RenderPipeline> {
    gpu_errors(
        device,
        "creating viewport premultiplication pipeline",
        || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Viewport premultiplication shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("premultiply.wgsl").into()),
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Viewport premultiplication pipeline"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: DISPLAY_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        },
    )
}

pub(super) struct Input {
    pub(super) color: ColorViews,
    binding: wgpu::BindGroup,
}

impl Input {
    pub(super) fn new(
        device: &wgpu::Device,
        extent: Extent,
        pipeline: &wgpu::RenderPipeline,
    ) -> Result<Self> {
        gpu_errors(device, "creating viewport straight-alpha target", || {
            let color = ColorViews::new(device, extent, "Viewport straight-alpha color");
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Viewport straight-alpha input"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color.display),
                }],
            });
            Self { color, binding }
        })
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport premultiplication"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.binding, &[]);
        pass.draw(0..3, 0..1);
    }
}
