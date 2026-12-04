use anyhow::Result;
use zeph_rhi::SCREEN_EDGES_SHADER;

use super::{DEPTH_FORMAT, HDR_FORMAT, Lighting, Surface};
use crate::gpu_errors;

impl Lighting {
    pub(crate) fn prepare_surface_effects(
        &mut self,
        device: &wgpu::Device,
        samples: u32,
        ambient_occlusion: bool,
        opaque_ao_depth: bool,
        screen_edges: bool,
    ) -> Result<()> {
        if !screen_edges {
            self.release_screen_edge_surface(ambient_occlusion);
        }
        if ambient_occlusion || screen_edges {
            let edges_only =
                !ambient_occlusion && (self.surface.is_none() || self.screen_edges_only_surface);
            self.prepare_surface(device, samples, opaque_ao_depth)?;
            self.screen_edges_only_surface = edges_only;
        } else {
            self.release_opaque_ao_depth();
        }
        if screen_edges && self.screen_edges.is_none() {
            let surface = self.surface.as_ref().expect("prepared screen edge surface");
            self.screen_edges = Some(gpu_errors(
                device,
                "creating wgpu screen edge pipeline",
                || pipeline(device, &self.scene_layout, &surface.layout, samples),
            )?);
        }
        Ok(())
    }

    pub(crate) fn release_screen_edge_surface(&mut self, keep_surface: bool) {
        if std::mem::take(&mut self.screen_edges_only_surface) && !keep_surface {
            self.surface = None;
            // The pipeline layout references the dropped surface's bind group layout.
            self.screen_edges = None;
        }
    }

    pub(super) fn draw_screen_edges(&self, pass: &mut wgpu::RenderPass<'_>, surface: &Surface) {
        pass.set_pipeline(self.screen_edges.as_ref().expect("prepared screen edges"));
        pass.set_bind_group(0, &self.scene_group, &[]);
        pass.set_bind_group(1, &surface.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn pipeline(
    device: &wgpu::Device,
    scene_layout: &wgpu::BindGroupLayout,
    surface_layout: &wgpu::BindGroupLayout,
    samples: u32,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Screen edge shader"),
        source: wgpu::ShaderSource::Wgsl(SCREEN_EDGES_SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Screen edge layout"),
        bind_group_layouts: &[Some(scene_layout), Some(surface_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("HDR screen edges"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_screen_edges"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_screen_edges"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
