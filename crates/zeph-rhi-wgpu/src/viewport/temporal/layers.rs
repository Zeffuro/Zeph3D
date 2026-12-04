use anyhow::Result;
use zeph_rhi::{Draw, DrawTexture, Frame, TEXTURE_SHADER};

use crate::{
    attachments::{self, DEPTH_FORMAT},
    gpu_errors,
    render::{Pipelines, RenderDevice, VERTEX_ATTRIBUTES, vertex_layout},
};

use super::{Temporal, pipeline, raster_depth_state, target, uniform, vertex_range};

pub(super) fn indexed_opaque(draw: &Draw) -> bool {
    !draw.is_screen_overlay() && !draw.is_standard_world_blend()
}

pub(super) struct DecalPass {
    pipeline: wgpu::RenderPipeline,
    settings: wgpu::BindGroup,
}

pub(super) struct HudPass {
    pipelines: Pipelines,
    depth: wgpu::TextureView,
}

impl Temporal {
    pub(super) fn prepare_layers(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
    ) -> Result<()> {
        let draws = frame.stream_draws();
        if self.decals.is_none() && draws.iter().copied().any(Draw::is_standard_world_blend) {
            self.decals = Some(DecalPass::new(render, &self.settings)?);
        }
        if draws.iter().any(|draw| draw.is_screen_overlay()) {
            for draw in draws.iter().filter(|draw| draw.is_screen_overlay()) {
                if let Some((texture, sampler)) = draw.custom_sprite_sampling() {
                    render.textures.prepare(&render.device, texture, sampler)?;
                }
            }
            if self.hud.is_none() {
                self.hud = Some(gpu_errors(
                    &render.device,
                    "creating temporal HUD pipelines",
                    || HudPass {
                        pipelines: Pipelines::new_overlay(
                            &render.device,
                            render.color_format,
                            render.textures.layout(),
                            Some(1),
                        ),
                        depth: attachments::attachment(
                            &render.device,
                            "Viewport temporal HUD depth",
                            self.extent,
                            DEPTH_FORMAT,
                            1,
                            wgpu::TextureUsages::RENDER_ATTACHMENT,
                        ),
                    },
                )?);
            }
        }
        Ok(())
    }

    pub(super) fn encode_overlay(
        &self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        frame: Frame<'_>,
    ) {
        let hud = self.hud.as_ref().expect("prepared temporal HUD");
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport temporal screen overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &hud.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        render.draw_temporal_hud(
            &mut pass,
            &hud.pipelines,
            frame,
            self.vertices.as_ref().expect("uploaded temporal HUD"),
        );
    }
}

impl DecalPass {
    fn new(render: &RenderDevice, settings: &wgpu::Buffer) -> Result<Self> {
        let device = &render.device;
        gpu_errors(device, "creating temporal decal pipeline", || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Viewport temporal decal shader"),
                source: wgpu::ShaderSource::Wgsl(
                    [
                        TEXTURE_SHADER,
                        concat!(
                            include_str!("../../../shaders/viewport/reprojection.wgsl"),
                            include_str!("../../../shaders/viewport/temporal/settings.wgsl"),
                            include_str!("../../../shaders/viewport/temporal/motion.wgsl"),
                            include_str!("../../../shaders/viewport/temporal/decal.wgsl"),
                        ),
                    ]
                    .join("\n")
                    .into(),
                ),
            });
            let uniforms = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Viewport temporal decal settings layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Viewport temporal decal layout"),
                bind_group_layouts: &[Some(render.textures.layout()), Some(&uniforms)],
                immediate_size: 0,
            });
            let color = target(render.color_format).map(|target| wgpu::ColorTargetState {
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                ..target
            });
            let depth = wgpu::DepthStencilState {
                depth_write_enabled: Some(false),
                ..raster_depth_state()
            };
            let pipeline = pipeline(
                device,
                &shader,
                ("Viewport temporal decals", Some(&layout)),
                ("vs_temporal_decal", "fs_blend"),
                &[vertex_layout(&VERTEX_ATTRIBUTES[..3])],
                &[color],
                Some(depth),
            );
            Self {
                pipeline,
                settings: device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Viewport temporal decal settings"),
                    layout: &uniforms,
                    entries: &[uniform(0, settings)],
                }),
            }
        })
    }

    pub(super) fn draw(
        &self,
        render: &RenderDevice,
        pass: &mut wgpu::RenderPass<'_>,
        vertices: &wgpu::Buffer,
        draws: impl Iterator<Item = Draw>,
    ) {
        let mut draws = draws.peekable();
        if draws.peek().is_none() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &self.settings, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        for draw in draws {
            let Some(DrawTexture::Sprite(handle)) = draw.texture else {
                unreachable!("temporal decals require a world sprite texture");
            };
            let binding = render
                .textures
                .get_sampled(handle, draw.sprite_sampler())
                .expect("prepared temporal decal texture");
            pass.set_bind_group(0, binding, &[]);
            pass.draw(vertex_range(&draw), 0..1);
        }
    }
}
