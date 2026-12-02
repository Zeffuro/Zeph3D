use std::collections::{HashMap, HashSet};

use anyhow::Result;
use wgpu::util::DeviceExt;
use zeph_rhi::{
    Frame,
    project_surface::{Parameters, SurfaceDraw, SurfaceKind},
};

use crate::gpu_errors;

use super::pipelines::{VERTEX_ATTRIBUTES, create_pipeline, vertex_layout};

const RETAINED_VARIANTS: usize = 64;

type Key = (u64, SurfaceKind, wgpu::TextureFormat, u32);

#[derive(Default)]
pub(super) struct Pipelines {
    layout: Option<wgpu::BindGroupLayout>,
    variants: HashMap<Key, wgpu::RenderPipeline>,
    parameters: HashMap<Parameters, wgpu::BindGroup>,
}

impl Pipelines {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        texture_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        samples: u32,
        frame: Frame<'_>,
    ) -> Result<()> {
        let layout = self.layout.get_or_insert_with(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Project surface parameter layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<Parameters>() as u64),
                    },
                    count: None,
                }],
            })
        });
        let prune_variants = self.variants.len() >= RETAINED_VARIANTS;
        let prune_parameters = self.parameters.len() >= RETAINED_VARIANTS;
        let mut active_variants = HashSet::new();
        let mut active_parameters = HashSet::new();
        for (kind, surface) in frame.project_surface_draws() {
            let key = (surface.program.revision(), kind, format, samples);
            if prune_variants {
                active_variants.insert(key);
            }
            if prune_parameters {
                active_parameters.insert(surface.parameters);
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = self.variants.entry(key) {
                zeph_profile::scope!("wgpu project surface pipeline compile");
                let pipeline = gpu_errors(device, "compiling project surface pipeline", || {
                    let textures = kind.samples_texture().then_some(texture_layout);
                    let pipeline_layout =
                        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                            label: Some("Project surface pipeline layout"),
                            bind_group_layouts: &[textures, Some(layout)],
                            immediate_size: 0,
                        });
                    create_pipeline(
                        device,
                        format,
                        surface.program.wgsl(),
                        ("zeph_vs", kind.fragment()),
                        Some(&pipeline_layout),
                        &[vertex_layout(&VERTEX_ATTRIBUTES[..4])],
                        (Some(samples), false, None),
                    )
                })?;
                slot.insert(pipeline);
            }
            self.parameters
                .entry(surface.parameters)
                .or_insert_with(|| {
                    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Project surface parameters"),
                        contents: bytemuck::bytes_of(&surface.parameters),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Project surface parameter bindings"),
                        layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    })
                });
        }
        if prune_variants {
            self.variants.retain(|key, _| active_variants.contains(key));
        }
        if prune_parameters {
            self.parameters
                .retain(|key, _| active_parameters.contains(key));
        }
        Ok(())
    }

    pub(super) fn bind(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: wgpu::TextureFormat,
        samples: u32,
        surface: SurfaceDraw<'_>,
        kind: SurfaceKind,
        texture: Option<&wgpu::BindGroup>,
    ) {
        let key = (surface.program.revision(), kind, format, samples);
        pass.set_pipeline(&self.variants[&key]);
        if let Some(texture) = texture {
            pass.set_bind_group(0, texture, &[]);
        }
        pass.set_bind_group(1, &self.parameters[&surface.parameters], &[]);
    }
}
