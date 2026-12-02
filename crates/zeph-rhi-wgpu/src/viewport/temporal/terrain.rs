use std::sync::Arc;

use anyhow::Result;
use zeph_rhi::{
    Frame, STANDARD_TERRAIN_SAMPLING_SHADER, TerrainPaint, TerrainPaintUniforms, TextureHandle,
};

use super::{
    LINEAR_FORMAT, MOTION_LAYOUT, Temporal, pipeline, raster_depth_state, target, texture, uniform,
};
use crate::{
    gpu_errors,
    render::{RenderDevice, VERTEX_ATTRIBUTES, vertex_layout},
};

#[derive(Clone, PartialEq)]
pub(super) struct TerrainAppearance {
    textures: [TextureHandle; 4],
    uniforms: Arc<TerrainPaintUniforms>,
}

pub(super) struct TerrainPass {
    pipeline: wgpu::RenderPipeline,
    history: [wgpu::BindGroup; 2],
}

impl Temporal {
    pub(super) fn terrain_appearance(&self, frame: Frame<'_>) -> Option<TerrainAppearance> {
        let paint = frame.terrain?;
        if let Some(old) = self
            .committed
            .as_ref()
            .and_then(|sample| sample.terrain.as_ref())
            && old.textures == paint.textures
            && old.uniforms.as_ref() == paint.uniforms
        {
            return Some(old.clone());
        }
        Some(TerrainAppearance {
            textures: paint.textures,
            uniforms: Arc::new(*paint.uniforms),
        })
    }

    pub(super) fn prepare_terrain(
        &mut self,
        render: &mut RenderDevice,
        paint: TerrainPaint<'_>,
    ) -> Result<()> {
        render.prepare_terrain(paint)?;
        if self.terrain.is_none() {
            let terrain = render
                .terrain
                .as_ref()
                .expect("prepared wgpu terrain bindings");
            let device = &render.device;
            self.terrain = Some(gpu_errors(
                device,
                "creating Standard temporal terrain pipeline",
                || {
                    let effects =
                        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                            label: Some("Standard temporal terrain history layout"),
                            entries: &[
                                wgpu::BindGroupLayoutEntry {
                                    binding: 2,
                                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                                    ty: wgpu::BindingType::Texture {
                                        sample_type: wgpu::TextureSampleType::Depth,
                                        view_dimension: wgpu::TextureViewDimension::D2,
                                        multisampled: false,
                                    },
                                    count: None,
                                },
                                wgpu::BindGroupLayoutEntry {
                                    binding: 3,
                                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                                    ty: wgpu::BindingType::Buffer {
                                        ty: wgpu::BufferBindingType::Uniform,
                                        has_dynamic_offset: false,
                                        min_binding_size: None,
                                    },
                                    count: None,
                                },
                            ],
                        });
                    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("Standard temporal terrain layout"),
                        bind_group_layouts: &[Some(&terrain.layout), Some(&effects)],
                        immediate_size: 0,
                    });
                    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("Standard temporal terrain shader"),
                        source: wgpu::ShaderSource::Wgsl(
                            [
                                zeph_rhi::SHADER,
                                STANDARD_TERRAIN_SAMPLING_SHADER,
                                concat!(
                                    include_str!("../../../shaders/viewport/reprojection.wgsl"),
                                    include_str!(
                                        "../../../shaders/viewport/temporal/settings.wgsl"
                                    ),
                                    include_str!("../../../shaders/viewport/temporal/motion.wgsl"),
                                    include_str!("../../../shaders/viewport/temporal/terrain.wgsl"),
                                ),
                            ]
                            .join("\n")
                            .into(),
                        ),
                    });
                    let pipeline = pipeline(
                        device,
                        &shader,
                        ("Standard temporal terrain", Some(&layout)),
                        ("vs_temporal_terrain", "fs_temporal_terrain"),
                        &[vertex_layout(&VERTEX_ATTRIBUTES), MOTION_LAYOUT],
                        &[target(LINEAR_FORMAT), target(LINEAR_FORMAT)],
                        Some(raster_depth_state()),
                    );
                    let history = self.history.each_ref().map(|slot| {
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Standard temporal terrain history"),
                            layout: &effects,
                            entries: &[texture(2, &slot.depth), uniform(3, &self.settings)],
                        })
                    });
                    TerrainPass { pipeline, history }
                },
            )?);
        }
        Ok(())
    }
}

impl TerrainPass {
    pub(super) fn draw(
        &self,
        render: &RenderDevice,
        pass: &mut wgpu::RenderPass<'_>,
        previous: usize,
        vertices: u32,
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, render.terrain.as_ref().unwrap().group(), &[]);
        pass.set_bind_group(1, &self.history[previous], &[]);
        pass.draw(0..vertices, 0..1);
    }
}
