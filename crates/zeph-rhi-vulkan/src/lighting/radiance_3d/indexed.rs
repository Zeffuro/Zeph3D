use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk::{self, DescriptorType as Type, ShaderStageFlags as Stage};

use crate::{buffer::BufferMemory, context::Gpu};

const FIELD_BINDING: u32 = 4;

pub(super) struct IndexedBindings {
    pub layout: vk::DescriptorSetLayout,
    pub set: vk::DescriptorSet,
    pool: vk::DescriptorPool,
    gpu: Rc<Gpu>,
}

impl IndexedBindings {
    pub fn new(gpu: &Rc<Gpu>, uniform: vk::DescriptorSet) -> Result<Self> {
        let mut bindings = Self {
            layout: vk::DescriptorSetLayout::null(),
            pool: vk::DescriptorPool::null(),
            set: vk::DescriptorSet::null(),
            gpu: gpu.clone(),
        };
        let device = &gpu.device;
        let entry = |binding, ty, stages| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(binding)
                .descriptor_type(ty)
                .descriptor_count(1)
                .stage_flags(stages)
        };
        let entries = [
            entry(0, Type::UNIFORM_BUFFER, Stage::VERTEX | Stage::FRAGMENT),
            entry(FIELD_BINDING, Type::STORAGE_BUFFER, Stage::VERTEX),
        ];
        bindings.layout = unsafe {
            device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&entries),
                None,
            )
        }
        .context("create Vulkan indexed radiance descriptor layout")?;
        let sizes = [Type::UNIFORM_BUFFER, Type::STORAGE_BUFFER]
            .map(|ty| vk::DescriptorPoolSize::default().ty(ty).descriptor_count(1));
        bindings.pool = unsafe {
            device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&sizes),
                None,
            )
        }
        .context("create Vulkan indexed radiance descriptor pool")?;
        let layouts = [bindings.layout];
        let alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(bindings.pool)
            .set_layouts(&layouts);
        bindings.set = unsafe { device.allocate_descriptor_sets(&alloc) }
            .context("allocate Vulkan indexed radiance descriptor set")?[0];
        let copy = vk::CopyDescriptorSet::default()
            .src_set(uniform)
            .dst_set(bindings.set)
            .descriptor_count(1);
        unsafe { device.update_descriptor_sets(&[], &[copy]) };
        Ok(bindings)
    }

    pub fn bind_field(&self, field: &BufferMemory) {
        let info = vk::DescriptorBufferInfo::default()
            .buffer(field.handle)
            .range(field.size as u64);
        let write = vk::WriteDescriptorSet::default()
            .dst_set(self.set)
            .dst_binding(FIELD_BINDING)
            .descriptor_type(Type::STORAGE_BUFFER)
            .buffer_info(std::slice::from_ref(&info));
        unsafe { self.gpu.device.update_descriptor_sets(&[write], &[]) };
    }
}

impl Drop for IndexedBindings {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_descriptor_pool(self.pool, None);
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.layout, None);
        }
    }
}
