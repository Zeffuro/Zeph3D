use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{Extent, SAMPLER_BINDING, TEXTURE_BINDING, TextureFormat, TextureUpload};

use crate::{
    context::{Gpu, submission_retired},
    presentation::subresource,
};

const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::TRANSFER_DST.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw(),
);

fn image_format(format: TextureFormat) -> vk::Format {
    match format {
        TextureFormat::Rgba8Srgb => vk::Format::R8G8B8A8_SRGB,
        TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        TextureFormat::Bc7Srgb => vk::Format::BC7_SRGB_BLOCK,
        TextureFormat::Bc7Unorm => vk::Format::BC7_UNORM_BLOCK,
    }
}

fn format_properties(gpu: &Gpu, format: TextureFormat) -> Result<vk::ImageFormatProperties> {
    ensure!(
        format.block_extent() == 1 || gpu.texture_compression_bc,
        "Vulkan adapter does not support BC texture compression"
    );
    gpu.image_format_properties(image_format(format), USAGE)
        .with_context(|| format!("query Vulkan texture format {format:?}"))
}

pub(crate) struct TextureBindings {
    pub layout: vk::DescriptorSetLayout,
    sampler: vk::Sampler,
    pending_upload: Option<PendingUpload>,
    gpu: Rc<Gpu>,
}

impl TextureBindings {
    pub fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let mut result = Self {
            layout: vk::DescriptorSetLayout::null(),
            sampler: vk::Sampler::null(),
            pending_upload: None,
            gpu,
        };
        let device = &result.gpu.device;
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(TEXTURE_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        result.layout = unsafe { device.create_descriptor_set_layout(&info, None) }
            .context("create Vulkan texture layout")?;
        let sampler = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::NEAREST)
            .min_filter(vk::Filter::NEAREST)
            .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .max_lod(vk::LOD_CLAMP_NONE);
        result.sampler = unsafe { device.create_sampler(&sampler, None) }
            .context("create Vulkan texture sampler")?;
        Ok(result)
    }

    pub fn supports_format(&self, format: TextureFormat) -> bool {
        format_properties(&self.gpu, format).is_ok()
    }

    pub fn retire_pending(&mut self) -> Result<()> {
        if let Some(upload) = &self.pending_upload {
            let result = self.gpu.recover_submission(upload.commands.fence);
            if submission_retired(result) {
                self.pending_upload = None;
            }
            result.context("retire pending Vulkan texture upload")?;
        }
        Ok(())
    }

    pub fn upload(&mut self, upload: TextureUpload<'_>) -> Result<Texture> {
        self.retire_pending()?;
        upload.validate()?;
        let properties = format_properties(&self.gpu, upload.format)?;
        let extent = copy_extent(upload.extent);
        let levels = upload.mips.len() as u32;
        ensure!(
            extent.width <= properties.max_extent.width
                && extent.height <= properties.max_extent.height
                && levels <= properties.max_mip_levels,
            "Vulkan texture extent or mip count exceeds format limits"
        );
        let (regions, size) = copy_regions(&upload)?;
        let device = &self.gpu.device;
        let format = image_format(upload.format);
        let mut texture = Texture {
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
            pool: vk::DescriptorPool::null(),
            descriptors: vk::DescriptorSet::null(),
            gpu: self.gpu.clone(),
        };
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(extent)
            .mip_levels(levels)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(USAGE);
        texture.image =
            unsafe { device.create_image(&info, None) }.context("create Vulkan texture image")?;
        let requirements = unsafe { device.get_image_memory_requirements(texture.image) };
        ensure!(
            requirements.size <= properties.max_resource_size,
            "Vulkan texture allocation exceeds format resource size limit"
        );
        let memory_type = self.gpu.memory_type(
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(texture.image);
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type)
            .push_next(&mut dedicated);
        texture.memory = unsafe { device.allocate_memory(&alloc, None) }
            .context("allocate Vulkan texture memory")?;
        unsafe { device.bind_image_memory(texture.image, texture.memory, 0) }
            .context("bind Vulkan texture memory")?;
        let range = subresource(vk::ImageAspectFlags::COLOR).level_count(levels);

        let staging = StagingBuffer::new(self.gpu.clone(), size)?;
        staging.write(&regions, upload.mips)?;
        let commands = UploadCommands::new(self.gpu.clone())?;
        let cmd = commands.record_copy(staging.buffer, texture.image, range, &regions)?;
        let submission = [cmd];
        let info = vk::SubmitInfo::default().command_buffers(&submission);
        let submitted = unsafe { device.queue_submit(self.gpu.queue, &[info], commands.fence) };
        let retired = match submitted {
            Ok(()) => self.gpu.wait_submission(commands.fence),
            Err(
                error @ (vk::Result::ERROR_DEVICE_LOST
                | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                | vk::Result::ERROR_OUT_OF_HOST_MEMORY),
            ) => {
                return Err(error).context("submit Vulkan texture upload");
            }
            Err(_) => self.gpu.recover_submission(commands.fence),
        };
        if let Err(error) = retired
            && !submission_retired(retired)
        {
            self.pending_upload = Some(PendingUpload {
                commands,
                _staging: staging,
                _texture: texture,
            });
            return Err(error).context("could not confirm Vulkan texture upload retirement");
        }
        submitted.context("submit Vulkan texture upload")?;
        retired.context("wait for Vulkan texture upload")?;

        let view = vk::ImageViewCreateInfo::default()
            .image(texture.image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(range);
        texture.view = unsafe { device.create_image_view(&view, None) }
            .context("create Vulkan texture view")?;
        texture.write_descriptors(self.layout, self.sampler)?;

        self.gpu.check_validation()?;
        Ok(texture)
    }
}

impl Drop for TextureBindings {
    fn drop(&mut self) {
        let _ = self.retire_pending();
        if let Some(upload) = self.pending_upload.take() {
            // Vulkan may still access the transfer's objects and device.
            std::mem::forget(upload);
        }
        unsafe {
            self.gpu.device.destroy_sampler(self.sampler, None);
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.layout, None);
        }
    }
}

pub(crate) struct Texture {
    pub descriptors: vk::DescriptorSet,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
    pool: vk::DescriptorPool,
    gpu: Rc<Gpu>,
}

impl Texture {
    fn write_descriptors(
        &mut self,
        layout: vk::DescriptorSetLayout,
        sampler: vk::Sampler,
    ) -> Result<()> {
        let device = &self.gpu.device;
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(1),
        ];
        let pool = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&sizes);
        self.pool = unsafe { device.create_descriptor_pool(&pool, None) }
            .context("create Vulkan texture descriptor pool")?;
        let layouts = [layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.pool)
            .set_layouts(&layouts);
        self.descriptors = unsafe { device.allocate_descriptor_sets(&info) }
            .context("allocate Vulkan texture descriptors")?[0];
        let view = [vk::DescriptorImageInfo::default()
            .image_view(self.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let sampler = [vk::DescriptorImageInfo::default().sampler(sampler)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.descriptors)
                .dst_binding(TEXTURE_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&view),
            vk::WriteDescriptorSet::default()
                .dst_set(self.descriptors)
                .dst_binding(SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&sampler),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };
        Ok(())
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            device.destroy_descriptor_pool(self.pool, None);
            device.destroy_image_view(self.view, None);
            device.destroy_image(self.image, None);
            device.free_memory(self.memory, None);
        }
    }
}

fn copy_extent(extent: Extent) -> vk::Extent3D {
    vk::Extent3D {
        width: extent.width,
        height: extent.height,
        depth: 1,
    }
}

fn copy_regions(upload: &TextureUpload<'_>) -> Result<(Vec<vk::BufferImageCopy>, usize)> {
    let mut regions = Vec::with_capacity(upload.mips.len());
    let mut size = 0_usize;
    for (level, bytes) in upload.mips.iter().enumerate() {
        // Validated mip lengths keep every offset aligned to the format's block size.
        let subresource = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .mip_level(level as u32)
            .layer_count(1);
        regions.push(
            vk::BufferImageCopy::default()
                .buffer_offset(size as u64)
                .image_subresource(subresource)
                .image_extent(copy_extent(upload.mip_extent(level))),
        );
        size = size
            .checked_add(bytes.len())
            .context("texture upload size overflow")?;
    }
    Ok((regions, size))
}

struct PendingUpload {
    commands: UploadCommands,
    _staging: StagingBuffer,
    _texture: Texture,
}

pub(crate) struct StagingBuffer {
    pub buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    gpu: Rc<Gpu>,
}

impl StagingBuffer {
    pub fn new(gpu: Rc<Gpu>, size: usize) -> Result<Self> {
        let mut staging = Self {
            buffer: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            gpu,
        };
        let gpu = &staging.gpu;
        let device = &gpu.device;
        let info = vk::BufferCreateInfo::default()
            .size(size as u64)
            .usage(vk::BufferUsageFlags::TRANSFER_SRC);
        staging.buffer = unsafe { device.create_buffer(&info, None) }
            .context("create Vulkan texture staging buffer")?;
        let requirements = unsafe { device.get_buffer_memory_requirements(staging.buffer) };
        let memory_type = gpu.memory_type(
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE,
        )?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type);
        staging.memory = unsafe { device.allocate_memory(&alloc, None) }
            .context("allocate Vulkan texture staging memory")?;
        unsafe { device.bind_buffer_memory(staging.buffer, staging.memory, 0) }
            .context("bind Vulkan texture staging memory")?;
        Ok(staging)
    }

    pub fn write(&self, regions: &[vk::BufferImageCopy], mips: &[Vec<u8>]) -> Result<()> {
        let device = &self.gpu.device;
        unsafe {
            let mapped = device
                .map_memory(self.memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                .context("map Vulkan texture staging memory")?
                .cast::<u8>();
            for (region, bytes) in regions.iter().zip(mips) {
                std::ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    mapped.add(region.buffer_offset as usize),
                    bytes.len(),
                );
            }
            let range = vk::MappedMemoryRange::default()
                .memory(self.memory)
                .size(vk::WHOLE_SIZE);
            let flushed = device.flush_mapped_memory_ranges(&[range]);
            device.unmap_memory(self.memory);
            flushed.context("flush Vulkan texture staging memory")
        }
    }
}

impl Drop for StagingBuffer {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_buffer(self.buffer, None);
            self.gpu.device.free_memory(self.memory, None);
        }
    }
}

struct UploadCommands {
    pool: vk::CommandPool,
    fence: vk::Fence,
    gpu: Rc<Gpu>,
}

impl UploadCommands {
    fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let mut upload = Self {
            pool: vk::CommandPool::null(),
            fence: vk::Fence::null(),
            gpu,
        };
        let gpu = &upload.gpu;
        let device = &gpu.device;
        let info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(gpu.queue_family)
            .flags(vk::CommandPoolCreateFlags::TRANSIENT);
        upload.pool = unsafe { device.create_command_pool(&info, None) }
            .context("create Vulkan texture upload command pool")?;
        upload.fence = unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) }
            .context("create Vulkan texture upload fence")?;
        Ok(upload)
    }

    fn record_copy(
        &self,
        source: vk::Buffer,
        image: vk::Image,
        range: vk::ImageSubresourceRange,
        regions: &[vk::BufferImageCopy],
    ) -> Result<vk::CommandBuffer> {
        let device = &self.gpu.device;
        let allocation = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.pool)
            .command_buffer_count(1);
        let commands = unsafe { device.allocate_command_buffers(&allocation) }
            .context("allocate Vulkan texture upload command buffer")?;
        let cmd = commands[0];
        let info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe { device.begin_command_buffer(cmd, &info) }?;
        record_image_upload(device, cmd, source, image, range, regions);
        unsafe { device.end_command_buffer(cmd) }?;
        Ok(cmd)
    }
}

pub(crate) fn record_image_upload(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    source: vk::Buffer,
    image: vk::Image,
    range: vk::ImageSubresourceRange,
    regions: &[vk::BufferImageCopy],
) {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};

    let barrier = vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(range)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
    let start = [barrier
        .old_layout(Layout::UNDEFINED)
        .new_layout(Layout::TRANSFER_DST_OPTIMAL)
        .dst_stage_mask(Stage::COPY)
        .dst_access_mask(Access::TRANSFER_WRITE)];
    let finish = [barrier
        .old_layout(Layout::TRANSFER_DST_OPTIMAL)
        .new_layout(Layout::SHADER_READ_ONLY_OPTIMAL)
        .src_stage_mask(Stage::COPY)
        .src_access_mask(Access::TRANSFER_WRITE)
        .dst_stage_mask(Stage::FRAGMENT_SHADER)
        .dst_access_mask(Access::SHADER_SAMPLED_READ)];
    unsafe {
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&start),
        );
        device.cmd_copy_buffer_to_image(cmd, source, image, Layout::TRANSFER_DST_OPTIMAL, regions);
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&finish),
        );
    }
}

impl Drop for UploadCommands {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_command_pool(self.pool, None);
            self.gpu.device.destroy_fence(self.fence, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_copy_regions_use_block_byte_offsets_and_logical_mip_extents() {
        let mips = [vec![0; 96], vec![0; 32], vec![0; 16], vec![0; 16]];
        let upload = TextureUpload {
            extent: Extent {
                width: 12,
                height: 8,
            },
            format: TextureFormat::Bc7Srgb,
            mips: &mips,
        };
        upload.validate().unwrap();
        let (regions, size) = copy_regions(&upload).unwrap();
        let offsets = regions
            .iter()
            .map(|region| region.buffer_offset)
            .collect::<Vec<_>>();
        let extents = regions
            .iter()
            .map(|region| (region.image_extent.width, region.image_extent.height))
            .collect::<Vec<_>>();
        assert_eq!(offsets, [0, 96, 128, 144]);
        assert_eq!(extents, [(12, 8), (6, 4), (3, 2), (1, 1)]);
        assert_eq!(size, 160);
    }
}
