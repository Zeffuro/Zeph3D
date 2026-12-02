use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    TerrainPaint, TerrainPaintUniforms, TextureAddressMode, TextureHandle, TextureSampler,
    TextureSlots,
};

use crate::{
    buffer::HostBuffer,
    context::Gpu,
    texture::{Texture, TextureBindings, TextureSet},
};

const BINDINGS: [vk::DescriptorType; 6] = [
    vk::DescriptorType::UNIFORM_BUFFER,
    vk::DescriptorType::SAMPLER,
    vk::DescriptorType::SAMPLED_IMAGE,
    vk::DescriptorType::SAMPLED_IMAGE,
    vk::DescriptorType::SAMPLED_IMAGE,
    vk::DescriptorType::SAMPLED_IMAGE,
];

pub(crate) struct TerrainBindings {
    layout: vk::DescriptorSetLayout,
    set: Option<TextureSet>,
    uniform: HostBuffer,
    sampler: vk::Sampler,
    textures: Option<[TextureHandle; 4]>,
    gpu: Rc<Gpu>,
}

impl TerrainBindings {
    pub fn new(gpu: &Rc<Gpu>, bindings: &mut TextureBindings) -> Result<Self> {
        let uniform = HostBuffer::new(
            gpu.clone(),
            size_of::<TerrainPaintUniforms>(),
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let sampler = bindings.sampler(TextureSampler {
            address_u: TextureAddressMode::Repeat,
            address_v: TextureAddressMode::Repeat,
            ..TextureSampler::trilinear()
        })?;
        let entries = std::array::from_fn::<_, { BINDINGS.len() }, _>(|index| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(10 + index as u32)
                .descriptor_type(BINDINGS[index])
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)
        });
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&entries);
        let mut terrain = Self {
            layout: unsafe { gpu.device.create_descriptor_set_layout(&info, None) }
                .context("create Vulkan terrain descriptor layout")?,
            set: None,
            uniform,
            sampler,
            textures: None,
            gpu: gpu.clone(),
        };
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(1),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(4),
        ];
        terrain.set = Some(TextureSet::with_pool_sizes(
            gpu.clone(),
            terrain.layout,
            &sizes,
        )?);
        Ok(terrain)
    }

    pub fn layout(&self) -> vk::DescriptorSetLayout {
        self.layout
    }

    pub fn set(&self) -> vk::DescriptorSet {
        self.set
            .as_ref()
            .expect("allocated terrain descriptors")
            .handle
    }

    pub fn prepare(
        &mut self,
        paint: TerrainPaint<'_>,
        textures: &TextureSlots<Texture>,
    ) -> Result<vk::DescriptorSet> {
        let set = self.set();
        if self.textures != Some(paint.textures) {
            let mut images = [vk::DescriptorImageInfo::default(); 4];
            for (image, texture) in images.iter_mut().zip(paint.textures) {
                let view = textures
                    .get(texture)
                    .context("invalid Vulkan terrain texture handle")?
                    .view;
                *image = vk::DescriptorImageInfo::default()
                    .image_view(view)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
            let buffer = [vk::DescriptorBufferInfo::default()
                .buffer(self.uniform.handle())
                .range(size_of::<TerrainPaintUniforms>() as u64)];
            let sampler = [vk::DescriptorImageInfo::default().sampler(self.sampler)];
            let write = |binding| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(binding)
                    .descriptor_type(BINDINGS[(binding - 10) as usize])
            };
            let writes = [
                write(10).buffer_info(&buffer),
                write(11).image_info(&sampler),
                write(12).image_info(&images[..1]),
                write(13).image_info(&images[1..2]),
                write(14).image_info(&images[2..3]),
                write(15).image_info(&images[3..]),
            ];
            unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
            self.textures = Some(paint.textures);
        }
        self.uniform
            .write(&[bytemuck::bytes_of(paint.uniforms)])
            .context("upload Vulkan terrain paint weights")?;
        Ok(set)
    }

    pub fn retire_texture(&mut self, texture: TextureHandle) {
        if self
            .textures
            .is_some_and(|textures| textures.contains(&texture))
        {
            self.textures = None;
        }
    }
}

impl Drop for TerrainBindings {
    fn drop(&mut self) {
        self.set = None;
        unsafe {
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.layout, None)
        };
    }
}
