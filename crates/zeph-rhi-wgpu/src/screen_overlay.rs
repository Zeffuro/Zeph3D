use anyhow::{Result, ensure};
use zeph_rhi::{MAX_SCREEN_OVERLAY_VERTICES, SCREEN_OVERLAY_SHADER, ScreenVertex};

use crate::{WgpuRenderer, gpu_errors};

pub(super) struct Overlay {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    count: u32,
}

impl Overlay {
    fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Screen overlay"),
            source: wgpu::ShaderSource::Wgsl(SCREEN_OVERLAY_SHADER.into()),
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Screen overlay"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: size_of::<ScreenVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4],
                }],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let pipeline = Self::pipeline(device, format);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Screen overlay vertices"),
            size: (MAX_SCREEN_OVERLAY_VERTICES * size_of::<ScreenVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            buffer,
            count: 0,
        }
    }

    pub(super) fn reformat(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Result<()> {
        self.pipeline = gpu_errors(device, "recreating screen overlay", || {
            Self::pipeline(device, format)
        })?;
        Ok(())
    }
}

impl WgpuRenderer {
    #[cfg(windows)]
    pub(super) fn has_screen_overlay(&self) -> bool {
        self.overlay
            .as_ref()
            .is_some_and(|overlay| overlay.count != 0)
    }

    pub(super) fn update_overlay(&mut self, vertices: &[ScreenVertex]) -> Result<()> {
        ensure!(
            vertices.len() <= MAX_SCREEN_OVERLAY_VERTICES && vertices.len().is_multiple_of(3),
            "invalid screen overlay vertex count"
        );
        if !vertices.is_empty() && self.overlay.is_none() {
            self.overlay = Some(gpu_errors(
                &self.render.device,
                "creating screen overlay",
                || Overlay::new(&self.render.device, self.config.format),
            )?);
        }
        if let Some(overlay) = &mut self.overlay {
            overlay.count = vertices.len() as u32;
            if !vertices.is_empty() {
                self.render
                    .queue
                    .write_buffer(&overlay.buffer, 0, bytemuck::cast_slice(vertices));
            }
        }
        Ok(())
    }

    pub(super) fn encode_overlay(
        overlay: Option<&Overlay>,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
    ) {
        let Some(overlay) = overlay.filter(|overlay| overlay.count != 0) else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Screen overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&overlay.pipeline);
        pass.set_vertex_buffer(0, overlay.buffer.slice(..));
        pass.draw(0..overlay.count, 0..1);
    }
}
