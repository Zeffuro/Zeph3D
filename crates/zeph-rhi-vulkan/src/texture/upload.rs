use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{
    Extent, TextureFormat, TextureSampler, TextureUpload, TextureUploadStage, Usage,
    texture_upload_plan,
};

use crate::{
    context::{Gpu, submission_retired},
    presentation::subresource,
};

use super::{Texture, TextureBindings, TextureSet, USAGE, format_properties, image_format};

impl TextureBindings {
    pub fn retire_pending(&mut self) -> Result<()> {
        if let Some(upload) = &self.queued_upload {
            let result = self.gpu.wait_submission(upload.commands.fence);
            if submission_retired(result) {
                self.queued_upload = None;
            }
            result.context("retire queued Vulkan texture upload")?;
        }
        if let Some(upload) = &self.pending_upload {
            let result = self.gpu.recover_submission(upload.commands.fence);
            if submission_retired(result) {
                self.pending_upload = None;
            }
            result.context("retire pending Vulkan texture upload")?;
        }
        Ok(())
    }

    pub fn upload(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<Texture>> {
        if uploads.is_empty() {
            return Ok(Vec::new());
        }
        ensure!(
            self.queued_upload.is_none(),
            "a Vulkan texture upload is already queued"
        );
        self.retire_pending()?;
        let (upload, submitted) = self.submit(uploads)?;
        let fence = upload.commands.fence;
        let retired = match submitted {
            Ok(()) => self.gpu.wait_submission(fence),
            Err(error) if submit_failed_without_pending_work(error) => {
                return Err(error).context("submit Vulkan texture upload batch");
            }
            Err(_) => self.gpu.recover_submission(fence),
        };
        if let Err(error) = retired
            && !submission_retired(retired)
        {
            self.pending_upload = Some(upload);
            return Err(error).context("could not confirm Vulkan texture upload retirement");
        }
        submitted.context("submit Vulkan texture upload batch")?;
        retired.context("wait for Vulkan texture upload batch")?;
        self.gpu.check_validation()?;
        Ok(upload.textures)
    }

    pub fn begin_upload(&mut self, upload: TextureUpload<'_>) -> Result<()> {
        ensure!(
            self.queued_upload.is_none() && self.pending_upload.is_none(),
            "a Vulkan texture upload has not retired"
        );
        let (upload, submitted) = self.submit(&[upload])?;
        match submitted {
            Ok(()) => self.queued_upload = Some(upload),
            Err(error) => {
                if !submit_failed_without_pending_work(error) {
                    self.pending_upload = Some(upload);
                }
                return Err(error).context("submit queued Vulkan texture upload");
            }
        }
        Ok(())
    }

    pub fn poll_upload(&mut self) -> Result<Option<Texture>> {
        let Some(upload) = &self.queued_upload else {
            return Ok(None);
        };
        match unsafe { self.gpu.device.get_fence_status(upload.commands.fence) } {
            Ok(false) => Ok(None),
            Ok(true) => {
                let mut upload = self
                    .queued_upload
                    .take()
                    .expect("queued Vulkan texture upload");
                self.gpu.check_validation()?;
                Ok(Some(
                    upload.textures.pop().expect("one queued Vulkan texture"),
                ))
            }
            Err(error) => {
                if error == vk::Result::ERROR_DEVICE_LOST {
                    self.queued_upload = None;
                }
                Err(error).context("poll queued Vulkan texture upload")
            }
        }
    }

    fn submit(
        &mut self,
        uploads: &[TextureUpload<'_>],
    ) -> Result<(PendingUpload, ash::prelude::VkResult<()>)> {
        for upload in uploads {
            upload.validate()?;
        }
        let mut batch = Vec::with_capacity(uploads.len());
        let mut size = 0;
        for (index, upload) in uploads.iter().enumerate() {
            let (regions, end) = copy_regions(upload, size)?;
            let (texture, range) = self
                .create_texture(upload)
                .with_context(|| format!("prepare Vulkan texture at batch index {index}"))?;
            batch.push(ImageCopy {
                texture,
                range,
                regions,
                mips: upload.mips,
            });
            size = end;
        }

        let staging = StagingBuffer::new(self.gpu.clone(), size)?;
        staging.write_batch(
            batch
                .iter()
                .map(|copy| (copy.regions.as_slice(), copy.mips)),
        )?;
        let commands = UploadCommands::new(self.gpu.clone())?;
        let cmd = commands.record_batch(staging.buffer, &batch)?;
        let upload = PendingUpload {
            commands,
            _staging: staging,
            textures: batch.into_iter().map(|copy| copy.texture).collect(),
        };
        let submission = [cmd];
        let info = vk::SubmitInfo::default().command_buffers(&submission);
        let device = &self.gpu.device;
        let submitted =
            unsafe { device.queue_submit(self.gpu.queue, &[info], upload.commands.fence) };
        Ok((upload, submitted))
    }

    fn create_texture(
        &mut self,
        upload: &TextureUpload<'_>,
    ) -> Result<(Texture, vk::ImageSubresourceRange)> {
        let properties = format_properties(&self.gpu, upload.format)?;
        let extent = copy_extent(upload.extent);
        let levels = upload.mips.len() as u32;
        ensure!(
            extent.width <= properties.max_extent.width
                && extent.height <= properties.max_extent.height
                && levels <= properties.max_mip_levels,
            "Vulkan texture extent or mip count exceeds format limits"
        );
        let device = &self.gpu.device;
        let format = image_format(upload.format);
        let mut texture = Texture {
            format: upload.format,
            white: matches!(
                upload.format,
                TextureFormat::Rgba8Unorm | TextureFormat::Rgba8Srgb
            ) && upload.mips[0].as_slice() == [255; 4],
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
            array_view: None,
            descriptors: None,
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

        let view = vk::ImageViewCreateInfo::default()
            .image(texture.image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(range);
        texture.view = unsafe { device.create_image_view(&view, None) }
            .context("create Vulkan texture view")?;
        if upload.format == TextureFormat::Rgba16Float {
            let view = view.view_type(vk::ImageViewType::TYPE_2D_ARRAY);
            texture.array_view = Some(
                unsafe { device.create_image_view(&view, None) }
                    .context("create Vulkan environment texture view")?,
            );
        }
        let sampler = self.sampler(TextureSampler::default())?;
        texture.descriptors = Some(TextureSet::single(
            self.gpu.clone(),
            self.layout,
            texture.view,
            sampler,
        )?);

        Ok((texture, range))
    }
}

fn submit_failed_without_pending_work(error: vk::Result) -> bool {
    matches!(
        error,
        vk::Result::ERROR_DEVICE_LOST
            | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
            | vk::Result::ERROR_OUT_OF_HOST_MEMORY
    )
}

fn copy_extent(extent: Extent) -> vk::Extent3D {
    vk::Extent3D {
        width: extent.width,
        height: extent.height,
        depth: 1,
    }
}

fn copy_regions(
    upload: &TextureUpload<'_>,
    offset: usize,
) -> Result<(Vec<vk::BufferImageCopy>, usize)> {
    let mut regions = Vec::with_capacity(upload.mips.len());
    let mut size = offset
        .checked_next_multiple_of(upload.format.block_size() as usize)
        .context("texture upload offset overflow")?;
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

struct ImageCopy<'a> {
    texture: Texture,
    range: vk::ImageSubresourceRange,
    regions: Vec<vk::BufferImageCopy>,
    mips: &'a [Vec<u8>],
}

pub(super) struct PendingUpload {
    commands: UploadCommands,
    _staging: StagingBuffer,
    textures: Vec<Texture>,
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
        self.write_batch([(regions, mips)])
    }

    fn write_batch<'a>(
        &self,
        uploads: impl IntoIterator<Item = (&'a [vk::BufferImageCopy], &'a [Vec<u8>])>,
    ) -> Result<()> {
        let device = &self.gpu.device;
        unsafe {
            let mapped = device
                .map_memory(self.memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                .context("map Vulkan texture staging memory")?
                .cast::<u8>();
            for (regions, mips) in uploads {
                for (region, bytes) in regions.iter().zip(mips) {
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr(),
                        mapped.add(region.buffer_offset as usize),
                        bytes.len(),
                    );
                }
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

    fn record_batch(
        &self,
        source: vk::Buffer,
        uploads: &[ImageCopy<'_>],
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
        for copy in uploads {
            record_image_upload(
                device,
                cmd,
                source,
                copy.texture.image,
                copy.range,
                &copy.regions,
            );
        }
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
    let barrier = vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(range)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
    let plan = texture_upload_plan();
    for (stage, transitions) in plan.steps() {
        for transition in transitions {
            debug_assert_eq!(transition.resource, plan.graph().output());
            let (old_layout, source_stage, source_access) = upload_image_usage(transition.before);
            let (new_layout, dest_stage, dest_access) = upload_image_usage(Some(transition.after));
            let barriers = [barrier
                .old_layout(old_layout)
                .new_layout(new_layout)
                .src_stage_mask(source_stage)
                .src_access_mask(source_access)
                .dst_stage_mask(dest_stage)
                .dst_access_mask(dest_access)];
            unsafe {
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
            }
        }
        if stage == TextureUploadStage::Copy {
            unsafe {
                device.cmd_copy_buffer_to_image(
                    cmd,
                    source,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    regions,
                );
            }
        }
    }
}

fn upload_image_usage(
    usage: Option<Usage>,
) -> (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2) {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};

    match usage {
        None => (Layout::UNDEFINED, Stage::NONE, Access::NONE),
        Some(Usage::TransferDestination) => (
            Layout::TRANSFER_DST_OPTIMAL,
            Stage::COPY,
            Access::TRANSFER_WRITE,
        ),
        Some(Usage::Sampled) => (
            Layout::SHADER_READ_ONLY_OPTIMAL,
            Stage::FRAGMENT_SHADER,
            Access::SHADER_SAMPLED_READ,
        ),
        _ => unreachable!("unsupported texture upload image usage {usage:?}"),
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
        let (regions, size) = copy_regions(&upload, 0).unwrap();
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
        let (regions, end) = copy_regions(&upload, 4).unwrap();
        assert_eq!(regions[0].buffer_offset, 16);
        assert_eq!(regions[3].buffer_offset, 160);
        assert_eq!(end, 176);
        assert!(copy_regions(&upload, usize::MAX).is_err());
    }
}
