use anyhow::Result;
use zeph_rhi::{TerrainPaint, TerrainPaintUniforms, TextureHandle};

use crate::{gpu_errors, texture::Textures};

pub(crate) struct TerrainBindings {
    pub(crate) layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    binding: Option<([TextureHandle; 4], wgpu::BindGroup)>,
}

impl TerrainBindings {
    pub(crate) fn new(device: &wgpu::Device) -> Result<Self> {
        gpu_errors(device, "creating wgpu terrain bindings", || {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Terrain paint uniforms"),
                size: size_of::<TerrainPaintUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Terrain repeat sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            });
            let entries = [
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(uniform.size()),
                },
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ];
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Terrain paint layout"),
                entries: &std::array::from_fn::<_, 6, _>(|index| wgpu::BindGroupLayoutEntry {
                    binding: 10 + index as u32,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: entries[index.min(2)],
                    count: None,
                }),
            });
            Self {
                layout,
                uniform,
                sampler,
                binding: None,
            }
        })
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        textures: &Textures,
        handles: [TextureHandle; 4],
    ) -> Result<()> {
        if self
            .binding
            .as_ref()
            .is_some_and(|(current, _)| *current == handles)
        {
            return Ok(());
        }
        let [a, b, c, d] = handles.map(|handle| textures.sampled_view(handle));
        let images = [a?, b?, c?, d?];
        let group = gpu_errors(device, "binding wgpu terrain textures", || {
            let resources = [
                self.uniform.as_entire_binding(),
                wgpu::BindingResource::Sampler(&self.sampler),
                wgpu::BindingResource::TextureView(images[0]),
                wgpu::BindingResource::TextureView(images[1]),
                wgpu::BindingResource::TextureView(images[2]),
                wgpu::BindingResource::TextureView(images[3]),
            ];
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Terrain paint textures"),
                layout: &self.layout,
                entries: &std::array::from_fn::<_, 6, _>(|index| wgpu::BindGroupEntry {
                    binding: 10 + index as u32,
                    resource: resources[index].clone(),
                }),
            })
        })?;
        self.binding = Some((handles, group));
        Ok(())
    }

    pub(crate) fn write(&self, queue: &wgpu::Queue, paint: TerrainPaint<'_>) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(paint.uniforms));
    }

    pub(crate) fn group(&self) -> &wgpu::BindGroup {
        &self
            .binding
            .as_ref()
            .expect("prepared wgpu terrain textures")
            .1
    }

    pub(crate) fn retire_texture(&mut self, handle: TextureHandle) {
        if self
            .binding
            .as_ref()
            .is_some_and(|(handles, _)| handles.contains(&handle))
        {
            self.binding = None;
        }
    }
}
