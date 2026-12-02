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
    if frame
        .visibility
        .is_some_and(|visibility| visibility.has_nonopaque())
    {
        return true;
    }
    frame
        .stream_draws()
        .iter()
        .filter(|draw| draw.raster_texture().is_none() && !draw.is_particle())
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
                source: wgpu::ShaderSource::Wgsl(
                    include_str!("../../shaders/viewport/premultiply.wgsl").into(),
                ),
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
    color: ColorViews,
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
}

pub(crate) struct Pass<'a> {
    pub(super) input: &'a Input,
    pub(super) pipeline: &'a wgpu::RenderPipeline,
    pub(super) output: &'a wgpu::TextureView,
}

impl Pass<'_> {
    pub(crate) fn render_input(&self) -> &wgpu::TextureView {
        &self.input.color.render
    }

    pub(crate) fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport premultiplication"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: self.output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(self.pipeline);
        pass.set_bind_group(0, &self.input.binding, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{AlphaMode, Draw, DrawTexture, Vertex};

    #[test]
    fn particles_use_the_opaque_viewport_without_alpha_conversion() -> Result<()> {
        let draw = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: None,
            alpha: AlphaMode::Blend,
        };
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[Vertex {
                color: [1.0, 0.0, 0.0, 0.5],
                ..Default::default()
            }; 3],
            material_details: &[],
            material_uvs: &[],
            draws: &[draw],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        frame.validate()?;
        assert!(!required(frame));
        let straight_alpha_frame = Frame {
            draws: &[Draw {
                alpha: AlphaMode::Opaque,
                ..draw
            }],
            ..frame
        };
        straight_alpha_frame.validate()?;
        assert!(required(straight_alpha_frame));
        let overlay = Frame {
            draws: &[Draw {
                texture: Some(DrawTexture::ScreenOverlay(None)),
                ..straight_alpha_frame.draws[0]
            }],
            ..straight_alpha_frame
        };
        overlay.validate()?;
        assert!(required(overlay));
        Ok(())
    }
}
