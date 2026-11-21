use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS, ENVIRONMENT_LEVELS, ENVIRONMENT_WIDTH, LightingFrame,
    LightingUniforms, LightingVertex, MAX_LIGHTING_VERTICES, environment_bytes,
};

use crate::{
    buffer::HostBuffer,
    context::Gpu,
    image::Image,
    presentation::subresource,
    texture::{StagingBuffer, record_image_upload},
};

pub(super) const VERTEX_OFFSET: u64 = size_of::<LightingUniforms>() as u64;
const SAMPLED_LAYOUT: vk::ImageLayout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;

pub(super) struct Inputs {
    pub buffer: HostBuffer,
}

impl Inputs {
    pub fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let capacity = VERTEX_OFFSET as usize + MAX_LIGHTING_VERTICES * size_of::<LightingVertex>();
        let buffer = HostBuffer::new(
            gpu,
            capacity,
            vk::BufferUsageFlags::UNIFORM_BUFFER | vk::BufferUsageFlags::VERTEX_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        Ok(Self { buffer })
    }

    pub fn write(&self, frame: LightingFrame<'_>, encode_srgb: bool) -> Result<()> {
        let mut uniforms = frame.uniforms;
        uniforms.settings[3] = if encode_srgb { 1.0 } else { 0.0 };
        self.buffer.write(&[
            bytemuck::bytes_of(&uniforms),
            bytemuck::cast_slice(frame.vertices),
        ])
    }
}

pub(super) struct EnvironmentUpload {
    staging: StagingBuffer,
    regions: Vec<vk::BufferImageCopy>,
    range: vk::ImageSubresourceRange,
}

impl EnvironmentUpload {
    pub fn new(gpu: Rc<Gpu>) -> Result<(Image, Self)> {
        let range = subresource(vk::ImageAspectFlags::COLOR)
            .level_count(ENVIRONMENT_LEVELS)
            .layer_count(ENVIRONMENT_LAYERS);
        let image = Image::new(
            gpu.clone(),
            vk::Extent2D {
                width: ENVIRONMENT_WIDTH,
                height: ENVIRONMENT_HEIGHT,
            },
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            range,
        )
        .context("create Vulkan lighting environment image")?;
        let mut mips = Vec::new();
        let mut regions = Vec::new();
        let mut size = 0;
        for layer in 0..ENVIRONMENT_LAYERS {
            for level in 0..ENVIRONMENT_LEVELS {
                let mip = environment_bytes(layer, level);
                let subresource = vk::ImageSubresourceLayers::default()
                    .aspect_mask(range.aspect_mask)
                    .base_array_layer(layer)
                    .layer_count(1)
                    .mip_level(level);
                regions.push(
                    vk::BufferImageCopy::default()
                        .buffer_offset(size as u64)
                        .image_subresource(subresource)
                        .image_extent(vk::Extent3D {
                            width: (ENVIRONMENT_WIDTH >> level).max(1),
                            height: (ENVIRONMENT_HEIGHT >> level).max(1),
                            depth: 1,
                        }),
                );
                size += mip.len();
                mips.push(mip);
            }
        }
        let staging = StagingBuffer::new(gpu, size)?;
        staging.write(&regions, &mips)?;
        Ok((
            image,
            Self {
                staging,
                regions,
                range,
            },
        ))
    }

    pub fn record(&self, device: &ash::Device, cmd: vk::CommandBuffer, image: vk::Image) {
        record_image_upload(
            device,
            cmd,
            self.staging.buffer,
            image,
            self.range,
            &self.regions,
        );
    }
}

pub(super) struct Bindings {
    pub uniform_layout: vk::DescriptorSetLayout,
    pub shade_layout: vk::DescriptorSetLayout,
    pub resolve_layout: vk::DescriptorSetLayout,
    pub uniform: vk::DescriptorSet,
    pub shade: vk::DescriptorSet,
    pub resolve: vk::DescriptorSet,
    pool: vk::DescriptorPool,
    sampler: vk::Sampler,
    gpu: Rc<Gpu>,
}

impl Bindings {
    pub fn new(gpu: Rc<Gpu>, inputs: &Inputs, shadow: &Image, env: &Image) -> Result<Self> {
        use vk::{DescriptorType as Type, ShaderStageFlags as Stage};

        let mut result = Self {
            uniform_layout: vk::DescriptorSetLayout::null(),
            shade_layout: vk::DescriptorSetLayout::null(),
            resolve_layout: vk::DescriptorSetLayout::null(),
            uniform: vk::DescriptorSet::null(),
            shade: vk::DescriptorSet::null(),
            resolve: vk::DescriptorSet::null(),
            pool: vk::DescriptorPool::null(),
            sampler: vk::Sampler::null(),
            gpu,
        };
        let device = &result.gpu.device;
        let binding = |index, ty, stages| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(index)
                .descriptor_type(ty)
                .descriptor_count(1)
                .stage_flags(stages)
        };
        let uniform = [binding(
            0,
            Type::UNIFORM_BUFFER,
            Stage::VERTEX | Stage::FRAGMENT,
        )];
        let shade = [
            binding(0, Type::SAMPLED_IMAGE, Stage::FRAGMENT),
            binding(1, Type::SAMPLED_IMAGE, Stage::FRAGMENT),
            binding(2, Type::SAMPLER, Stage::FRAGMENT),
        ];
        let layout = |bindings| {
            let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings);
            unsafe { device.create_descriptor_set_layout(&info, None) }
        };
        result.uniform_layout = layout(&uniform)?;
        result.shade_layout = layout(&shade)?;
        result.resolve_layout = layout(&shade[..2])?;
        let pool_size = |ty, count| {
            vk::DescriptorPoolSize::default()
                .ty(ty)
                .descriptor_count(count)
        };
        let sizes = [
            pool_size(Type::UNIFORM_BUFFER, 1),
            pool_size(Type::SAMPLED_IMAGE, 4),
            pool_size(Type::SAMPLER, 1),
        ];
        result.pool = unsafe {
            device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(3)
                    .pool_sizes(&sizes),
                None,
            )
        }?;
        let layouts = [
            result.uniform_layout,
            result.shade_layout,
            result.resolve_layout,
        ];
        let alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(result.pool)
            .set_layouts(&layouts);
        let sets = unsafe { device.allocate_descriptor_sets(&alloc) }?;
        result.uniform = sets[0];
        result.shade = sets[1];
        result.resolve = sets[2];
        let sampler = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::REPEAT)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .max_lod((ENVIRONMENT_LEVELS - 1) as f32);
        result.sampler = unsafe { device.create_sampler(&sampler, None) }?;
        let uniform_info = [vk::DescriptorBufferInfo::default()
            .buffer(inputs.buffer.handle())
            .range(VERTEX_OFFSET)];
        let shadow_info = [sampled(shadow.view)];
        let env_info = [sampled(env.view)];
        let sampler_info = [vk::DescriptorImageInfo::default().sampler(result.sampler)];
        let writes = [
            descriptor(result.uniform, 0, Type::UNIFORM_BUFFER).buffer_info(&uniform_info),
            descriptor(result.shade, 0, Type::SAMPLED_IMAGE).image_info(&shadow_info),
            descriptor(result.shade, 1, Type::SAMPLED_IMAGE).image_info(&env_info),
            descriptor(result.shade, 2, Type::SAMPLER).image_info(&sampler_info),
            descriptor(result.resolve, 1, Type::SAMPLED_IMAGE).image_info(&shadow_info),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };
        Ok(result)
    }

    pub fn set_hdr(&self, view: vk::ImageView) {
        let hdr = [sampled(view)];
        let writes =
            [descriptor(self.resolve, 0, vk::DescriptorType::SAMPLED_IMAGE).image_info(&hdr)];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
    }
}

impl Drop for Bindings {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            device.destroy_descriptor_pool(self.pool, None);
            device.destroy_sampler(self.sampler, None);
            for layout in [self.uniform_layout, self.shade_layout, self.resolve_layout] {
                device.destroy_descriptor_set_layout(layout, None);
            }
        }
    }
}

fn sampled(view: vk::ImageView) -> vk::DescriptorImageInfo {
    vk::DescriptorImageInfo::default()
        .image_view(view)
        .image_layout(SAMPLED_LAYOUT)
}

fn descriptor<'a>(
    set: vk::DescriptorSet,
    binding: u32,
    ty: vk::DescriptorType,
) -> vk::WriteDescriptorSet<'a> {
    vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .descriptor_type(ty)
}
