use std::rc::Rc;

use anyhow::{Result, ensure};
use ash::vk;

use crate::context::Gpu;

pub(crate) struct Image {
    pub handle: vk::Image,
    pub view: vk::ImageView,
    memory: vk::DeviceMemory,
    gpu: Rc<Gpu>,
}

impl Image {
    pub fn new(
        gpu: Rc<Gpu>,
        extent: vk::Extent2D,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        range: vk::ImageSubresourceRange,
    ) -> Result<Self> {
        Self::new_with_samples(
            gpu,
            extent,
            format,
            usage,
            range,
            vk::SampleCountFlags::TYPE_1,
        )
    }

    pub fn new_with_samples(
        gpu: Rc<Gpu>,
        extent: vk::Extent2D,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        range: vk::ImageSubresourceRange,
        samples: vk::SampleCountFlags,
    ) -> Result<Self> {
        let properties = gpu.image_format_properties(format, usage)?;
        ensure!(
            extent.width <= properties.max_extent.width
                && extent.height <= properties.max_extent.height
                && range.level_count <= properties.max_mip_levels
                && range.layer_count <= properties.max_array_layers
                && properties.sample_counts.contains(samples),
            "Vulkan image exceeds format limits"
        );
        let mut result = Self {
            handle: vk::Image::null(),
            view: vk::ImageView::null(),
            memory: vk::DeviceMemory::null(),
            gpu,
        };
        let device = &result.gpu.device;
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width: extent.width,
                height: extent.height,
                depth: 1,
            })
            .mip_levels(range.level_count)
            .array_layers(range.layer_count)
            .samples(samples)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage);
        result.handle = unsafe { device.create_image(&info, None) }?;
        let req = unsafe { device.get_image_memory_requirements(result.handle) };
        ensure!(
            req.size <= properties.max_resource_size,
            "Vulkan image exceeds the maximum resource size"
        );
        let index = result
            .gpu
            .memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(result.handle);
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(index)
            .push_next(&mut dedicated);
        result.memory = unsafe { device.allocate_memory(&alloc, None) }?;
        unsafe { device.bind_image_memory(result.handle, result.memory, 0) }?;
        let view_type = if range.layer_count == 1 {
            vk::ImageViewType::TYPE_2D
        } else {
            vk::ImageViewType::TYPE_2D_ARRAY
        };
        let view = vk::ImageViewCreateInfo::default()
            .image(result.handle)
            .view_type(view_type)
            .format(format)
            .subresource_range(range);
        result.view = unsafe { device.create_image_view(&view, None) }?;
        Ok(result)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_image_view(self.view, None);
            self.gpu.device.destroy_image(self.handle, None);
            self.gpu.device.free_memory(self.memory, None);
        }
    }
}
