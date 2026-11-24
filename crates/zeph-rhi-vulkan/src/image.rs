use std::rc::Rc;

use anyhow::{Result, ensure};
use ash::vk;

use crate::context::Gpu;

pub(crate) struct Image {
    pub handle: vk::Image,
    pub view: vk::ImageView,
    allocation: Option<Allocation>,
    gpu: Rc<Gpu>,
}

enum Allocation {
    Dedicated(vk::DeviceMemory),
    Shared(Rc<SharedAllocation>),
}

struct SharedAllocation {
    handle: vk::DeviceMemory,
    gpu: Rc<Gpu>,
}

#[derive(Clone, Copy)]
pub(crate) struct AliasImage {
    pub extent: vk::Extent2D,
    pub format: vk::Format,
    pub usage: vk::ImageUsageFlags,
    pub range: vk::ImageSubresourceRange,
    pub samples: vk::SampleCountFlags,
}

impl Drop for SharedAllocation {
    fn drop(&mut self) {
        unsafe { self.gpu.device.free_memory(self.handle, None) };
    }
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
        let info = image_info(extent, format, usage, range, samples);
        let mut result = Self::unbound(gpu, &info)?;
        let device = &result.gpu.device;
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
        let memory = unsafe { device.allocate_memory(&alloc, None) }?;
        result.bind(Allocation::Dedicated(memory), format, range)?;
        Ok(result)
    }

    pub fn alias_pair(gpu: &Rc<Gpu>, configs: [AliasImage; 2]) -> Result<Option<[Self; 2]>> {
        let Some((first, first_limit)) = Self::unbound_alias(gpu, configs[0])? else {
            return Ok(None);
        };
        let Some((second, second_limit)) = Self::unbound_alias(gpu, configs[1])? else {
            return Ok(None);
        };
        let mut images = [first, second];
        let mut size = 0;
        let mut types = u32::MAX;
        for (image, limit) in images.iter().zip([first_limit, second_limit]) {
            let mut dedicated = vk::MemoryDedicatedRequirements::default();
            let mut requires = vk::MemoryRequirements2::default().push_next(&mut dedicated);
            let info = vk::ImageMemoryRequirementsInfo2::default().image(image.handle);
            unsafe {
                gpu.device
                    .get_image_memory_requirements2(&info, &mut requires)
            };
            let requirements = requires.memory_requirements;
            if dedicated.requires_dedicated_allocation != vk::FALSE || requirements.size > limit {
                return Ok(None);
            }
            size = size.max(requirements.size);
            types &= requirements.memory_type_bits;
        }
        let Ok(index) = gpu.memory_type(types, vk::MemoryPropertyFlags::DEVICE_LOCAL) else {
            return Ok(None);
        };
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(size)
            .memory_type_index(index);
        let memory = Rc::new(SharedAllocation {
            handle: unsafe { gpu.device.allocate_memory(&alloc, None) }?,
            gpu: gpu.clone(),
        });
        for (image, config) in images.iter_mut().zip(configs) {
            image.bind(
                Allocation::Shared(memory.clone()),
                config.format,
                config.range,
            )?;
        }
        Ok(Some(images))
    }

    fn unbound_alias(gpu: &Rc<Gpu>, config: AliasImage) -> Result<Option<(Self, u64)>> {
        let AliasImage {
            extent,
            format,
            usage,
            range,
            samples,
        } = config;
        let flags = vk::ImageCreateFlags::ALIAS;
        let properties = match gpu.image_format_properties_with_flags(format, usage, flags) {
            Ok(properties) => properties,
            Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if !properties.sample_counts.contains(samples)
            || extent.width > properties.max_extent.width
            || extent.height > properties.max_extent.height
            || range.level_count > properties.max_mip_levels
            || range.layer_count > properties.max_array_layers
        {
            return Ok(None);
        }
        let info = image_info(extent, format, usage, range, samples).flags(flags);
        Ok(Some((
            Self::unbound(gpu.clone(), &info)?,
            properties.max_resource_size,
        )))
    }

    fn unbound(gpu: Rc<Gpu>, info: &vk::ImageCreateInfo<'_>) -> Result<Self> {
        Ok(Self {
            handle: unsafe { gpu.device.create_image(info, None) }?,
            view: vk::ImageView::null(),
            allocation: None,
            gpu,
        })
    }

    fn bind(
        &mut self,
        allocation: Allocation,
        format: vk::Format,
        range: vk::ImageSubresourceRange,
    ) -> Result<()> {
        let memory = match &allocation {
            Allocation::Dedicated(handle) => *handle,
            Allocation::Shared(memory) => memory.handle,
        };
        self.allocation = Some(allocation);
        let device = &self.gpu.device;
        unsafe { device.bind_image_memory(self.handle, memory, 0) }?;
        let view_type = if range.layer_count == 1 {
            vk::ImageViewType::TYPE_2D
        } else {
            vk::ImageViewType::TYPE_2D_ARRAY
        };
        let view = vk::ImageViewCreateInfo::default()
            .image(self.handle)
            .view_type(view_type)
            .format(format)
            .subresource_range(range);
        self.view = unsafe { device.create_image_view(&view, None) }?;
        Ok(())
    }

    #[cfg(test)]
    pub fn shares_allocation(&self, other: &Self) -> bool {
        matches!((&self.allocation, &other.allocation), (Some(Allocation::Shared(left)), Some(Allocation::Shared(right))) if Rc::ptr_eq(left, right))
    }
}

fn image_info(
    extent: vk::Extent2D,
    format: vk::Format,
    usage: vk::ImageUsageFlags,
    range: vk::ImageSubresourceRange,
    samples: vk::SampleCountFlags,
) -> vk::ImageCreateInfo<'static> {
    vk::ImageCreateInfo::default()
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
        .usage(usage)
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_image_view(self.view, None);
            self.gpu.device.destroy_image(self.handle, None);
            if let Some(Allocation::Dedicated(memory)) = self.allocation {
                self.gpu.device.free_memory(memory, None);
            }
        }
    }
}
