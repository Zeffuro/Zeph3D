use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    ENVIRONMENT_BRDF_SIZE, ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS, ENVIRONMENT_LEVELS,
    ENVIRONMENT_WIDTH, LightingFrame, LightingUniforms, LightingVertex, MAX_LIGHTING_VERTICES,
    environment_brdf_bytes, environment_bytes,
};

use crate::{
    buffer::HostBuffer,
    context::Gpu,
    image::Image,
    presentation::subresource,
    texture::{StagingBuffer, record_image_upload},
};

use super::material_decals::MaterialDecals;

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

pub(super) struct Environment {
    pub map: Image,
    brdf: Image,
}

pub(super) struct EnvironmentUpload {
    staging: StagingBuffer,
    regions: Vec<vk::BufferImageCopy>,
    map_range: vk::ImageSubresourceRange,
}

impl EnvironmentUpload {
    pub fn new(gpu: Rc<Gpu>) -> Result<(Environment, Self)> {
        let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
        let brdf_range = subresource(vk::ImageAspectFlags::COLOR);
        let map_range = brdf_range
            .level_count(ENVIRONMENT_LEVELS)
            .layer_count(ENVIRONMENT_LAYERS);
        let map = Image::new(
            gpu.clone(),
            vk::Extent2D {
                width: ENVIRONMENT_WIDTH,
                height: ENVIRONMENT_HEIGHT,
            },
            vk::Format::R8G8B8A8_UNORM,
            usage,
            map_range,
        )
        .context("create Vulkan lighting environment image")?;
        let brdf = Image::new(
            gpu.clone(),
            vk::Extent2D {
                width: ENVIRONMENT_BRDF_SIZE,
                height: ENVIRONMENT_BRDF_SIZE,
            },
            vk::Format::R16G16B16A16_SFLOAT,
            usage,
            brdf_range,
        )
        .context("create Vulkan environment BRDF image")?;

        let brdf_bytes = environment_brdf_bytes();
        let mut size = brdf_bytes.len();
        let mut mips = vec![brdf_bytes.to_vec()];
        let mut regions = vec![
            vk::BufferImageCopy::default()
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(brdf_range.aspect_mask)
                        .layer_count(1),
                )
                .image_extent(vk::Extent3D {
                    width: ENVIRONMENT_BRDF_SIZE,
                    height: ENVIRONMENT_BRDF_SIZE,
                    depth: 1,
                }),
        ];
        for layer in 0..ENVIRONMENT_LAYERS {
            for level in 0..ENVIRONMENT_LEVELS {
                let mip = environment_bytes(layer, level);
                let subresource = vk::ImageSubresourceLayers::default()
                    .aspect_mask(map_range.aspect_mask)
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
            Environment { map, brdf },
            Self {
                staging,
                regions,
                map_range,
            },
        ))
    }

    pub fn record(&self, device: &ash::Device, cmd: vk::CommandBuffer, environment: &Environment) {
        let (brdf, map) = self.regions.split_at(1);
        record_image_upload(
            device,
            cmd,
            self.staging.buffer,
            environment.brdf.handle,
            subresource(self.map_range.aspect_mask),
            brdf,
        );
        record_image_upload(
            device,
            cmd,
            self.staging.buffer,
            environment.map.handle,
            self.map_range,
            map,
        );
    }
}

pub(super) struct Bindings {
    pub uniform_layout: vk::DescriptorSetLayout,
    pub shade_layout: vk::DescriptorSetLayout,
    pub resolve_layout: vk::DescriptorSetLayout,
    pub sampled_layout: vk::DescriptorSetLayout,
    pub uniform: vk::DescriptorSet,
    pub shade: vk::DescriptorSet,
    pub resolve: vk::DescriptorSet,
    pub bloom: vk::DescriptorSet,
    pub surface: vk::DescriptorSet,
    pub material_decals: MaterialDecals,
    pool: vk::DescriptorPool,
    sampler: vk::Sampler,
    pub environment_view: vk::ImageView,
    shadow_view: vk::ImageView,
    local_shadow_view: vk::ImageView,
    gpu: Rc<Gpu>,
}

impl Bindings {
    pub fn new(gpu: Rc<Gpu>, inputs: &Inputs, env: &Environment) -> Result<Self> {
        use vk::{DescriptorType as Type, ShaderStageFlags as Stage};

        let mut result = Self {
            uniform_layout: vk::DescriptorSetLayout::null(),
            shade_layout: vk::DescriptorSetLayout::null(),
            resolve_layout: vk::DescriptorSetLayout::null(),
            sampled_layout: vk::DescriptorSetLayout::null(),
            uniform: vk::DescriptorSet::null(),
            shade: vk::DescriptorSet::null(),
            resolve: vk::DescriptorSet::null(),
            bloom: vk::DescriptorSet::null(),
            surface: vk::DescriptorSet::null(),
            material_decals: MaterialDecals::new(gpu.clone(), env.brdf.view)?,
            pool: vk::DescriptorPool::null(),
            sampler: vk::Sampler::null(),
            environment_view: env.map.view,
            shadow_view: vk::ImageView::null(),
            local_shadow_view: vk::ImageView::null(),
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
            binding(3, Type::SAMPLED_IMAGE, Stage::FRAGMENT),
            binding(4, Type::SAMPLED_IMAGE, Stage::FRAGMENT),
            binding(6, Type::SAMPLED_IMAGE, Stage::FRAGMENT),
            binding(7, Type::SAMPLED_IMAGE, Stage::FRAGMENT),
            binding(8, Type::SAMPLER, Stage::FRAGMENT),
            binding(9, Type::UNIFORM_BUFFER, Stage::FRAGMENT),
            binding(10, Type::UNIFORM_BUFFER, Stage::FRAGMENT),
        ];
        let layout = |bindings| {
            let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings);
            unsafe { device.create_descriptor_set_layout(&info, None) }
        };
        result.uniform_layout = layout(&uniform)?;
        result.shade_layout = layout(&shade)?;
        result.resolve_layout = layout(&shade[..2])?;
        result.sampled_layout = layout(&shade[..1])?;
        let pool_size = |ty, count| {
            vk::DescriptorPoolSize::default()
                .ty(ty)
                .descriptor_count(count)
        };
        let sizes = [
            pool_size(Type::UNIFORM_BUFFER, 3),
            pool_size(Type::SAMPLED_IMAGE, 10),
            pool_size(Type::SAMPLER, 2),
        ];
        result.pool = unsafe {
            device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(5)
                    .pool_sizes(&sizes),
                None,
            )
        }?;
        let layouts = [
            result.uniform_layout,
            result.shade_layout,
            result.resolve_layout,
            result.sampled_layout,
            result.sampled_layout,
        ];
        let alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(result.pool)
            .set_layouts(&layouts);
        let sets = unsafe { device.allocate_descriptor_sets(&alloc) }?;
        result.uniform = sets[0];
        result.shade = sets[1];
        result.resolve = sets[2];
        result.bloom = sets[3];
        result.surface = sets[4];
        let sampler = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::REPEAT)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .max_lod(vk::LOD_CLAMP_NONE);
        result.sampler = unsafe { device.create_sampler(&sampler, None) }?;
        let uniform_info = [vk::DescriptorBufferInfo::default()
            .buffer(inputs.buffer.handle())
            .range(VERTEX_OFFSET)];
        let env_info = [sampled(env.map.view)];
        let brdf_info = [sampled(env.brdf.view)];
        let sampler_info = [vk::DescriptorImageInfo::default().sampler(result.sampler)];
        let writes = [
            descriptor(result.uniform, 0, Type::UNIFORM_BUFFER).buffer_info(&uniform_info),
            descriptor(result.shade, 1, Type::SAMPLED_IMAGE).image_info(&env_info),
            descriptor(result.shade, 2, Type::SAMPLER).image_info(&sampler_info),
            descriptor(result.shade, 4, Type::SAMPLED_IMAGE).image_info(&brdf_info),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };
        result.material_decals.bind(result.shade);
        Ok(result)
    }

    pub fn set_environment(&mut self, view: vk::ImageView) {
        if self.environment_view == view {
            return;
        }
        let env = [sampled(view)];
        let writes =
            [descriptor(self.shade, 1, vk::DescriptorType::SAMPLED_IMAGE).image_info(&env)];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
        self.environment_view = view;
    }

    pub fn set_shadow(&mut self, view: vk::ImageView) {
        if self.shadow_view == view {
            return;
        }
        let shadow = [sampled(view)];
        let writes = [
            descriptor(self.shade, 0, vk::DescriptorType::SAMPLED_IMAGE).image_info(&shadow),
            descriptor(self.resolve, 1, vk::DescriptorType::SAMPLED_IMAGE).image_info(&shadow),
        ];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
        self.shadow_view = view;
    }

    pub fn set_local_shadow(&mut self, view: vk::ImageView) {
        if self.local_shadow_view == view {
            return;
        }
        let shadow = [sampled(view)];
        let writes =
            [descriptor(self.shade, 3, vk::DescriptorType::SAMPLED_IMAGE).image_info(&shadow)];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
        self.local_shadow_view = view;
    }

    pub fn set_hdr(&self, view: vk::ImageView) {
        let hdr = [sampled(view)];
        let writes =
            [descriptor(self.resolve, 0, vk::DescriptorType::SAMPLED_IMAGE).image_info(&hdr)];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
    }

    pub fn set_bloom(&self, view: vk::ImageView) {
        let bloom = [sampled(view)];
        let writes =
            [descriptor(self.bloom, 0, vk::DescriptorType::SAMPLED_IMAGE).image_info(&bloom)];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
    }

    pub fn set_surface(&self, view: vk::ImageView) {
        let surface = [sampled(view)];
        let writes =
            [descriptor(self.surface, 0, vk::DescriptorType::SAMPLED_IMAGE).image_info(&surface)];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
    }
}

impl Drop for Bindings {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            device.destroy_descriptor_pool(self.pool, None);
            device.destroy_sampler(self.sampler, None);
            for layout in [
                self.uniform_layout,
                self.shade_layout,
                self.resolve_layout,
                self.sampled_layout,
            ] {
                device.destroy_descriptor_set_layout(layout, None);
            }
        }
    }
}

pub(super) fn sampled(view: vk::ImageView) -> vk::DescriptorImageInfo {
    vk::DescriptorImageInfo::default()
        .image_view(view)
        .image_layout(SAMPLED_LAYOUT)
}

pub(super) fn descriptor<'a>(
    set: vk::DescriptorSet,
    binding: u32,
    ty: vk::DescriptorType,
) -> vk::WriteDescriptorSet<'a> {
    vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .descriptor_type(ty)
}
