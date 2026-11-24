use std::{ops::Range, ptr, rc::Rc};

use anyhow::{Context, Result, ensure};
use ash::vk;

use crate::context::Gpu;

pub(crate) struct BufferMemory {
    pub handle: vk::Buffer,
    pub size: usize,
    memory: vk::DeviceMemory,
    flags: vk::MemoryPropertyFlags,
    gpu: Rc<Gpu>,
}

impl BufferMemory {
    pub fn new(
        gpu: Rc<Gpu>,
        size: usize,
        usage: vk::BufferUsageFlags,
        required: vk::MemoryPropertyFlags,
        preferred: vk::MemoryPropertyFlags,
    ) -> Result<Self> {
        ensure!(size > 0, "Vulkan buffer must have positive size");
        let info = vk::BufferCreateInfo::default()
            .size(size as u64)
            .usage(usage);
        let mut buffer = Self {
            handle: unsafe { gpu.device.create_buffer(&info, None) }?,
            size,
            memory: vk::DeviceMemory::null(),
            flags: vk::MemoryPropertyFlags::empty(),
            gpu,
        };
        let device = &buffer.gpu.device;
        let req = unsafe { device.get_buffer_memory_requirements(buffer.handle) };
        let index = buffer
            .gpu
            .memory_type(req.memory_type_bits, required | preferred)
            .or_else(|_| buffer.gpu.memory_type(req.memory_type_bits, required))?;
        buffer.flags = buffer.gpu.memory_flags(index);
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(buffer.handle);
        let allocation = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(index)
            .push_next(&mut dedicated);
        buffer.memory = unsafe { device.allocate_memory(&allocation, None) }?;
        unsafe { device.bind_buffer_memory(buffer.handle, buffer.memory, 0) }?;
        Ok(buffer)
    }
}

impl Drop for BufferMemory {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_buffer(self.handle, None);
            self.gpu.device.free_memory(self.memory, None);
        }
    }
}

pub(crate) struct HostBuffer(BufferMemory);

impl HostBuffer {
    pub fn new(
        gpu: Rc<Gpu>,
        size: usize,
        usage: vk::BufferUsageFlags,
        preferred: vk::MemoryPropertyFlags,
    ) -> Result<Self> {
        Ok(Self(BufferMemory::new(
            gpu,
            size,
            usage,
            vk::MemoryPropertyFlags::HOST_VISIBLE,
            preferred,
        )?))
    }

    pub fn handle(&self) -> vk::Buffer {
        self.0.handle
    }

    pub fn allocation(&self) -> &BufferMemory {
        &self.0
    }

    fn size(&self) -> usize {
        self.0.size
    }

    pub fn write(&self, parts: &[&[u8]]) -> Result<()> {
        self.write_parts(0, parts)
    }

    pub fn write_at(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        self.write_parts(offset, &[bytes])
    }

    fn write_parts(&self, offset: usize, parts: &[&[u8]]) -> Result<()> {
        let bytes = parts
            .iter()
            .try_fold(offset, |total, part| total.checked_add(part.len()))
            .context("Vulkan host buffer write size overflow")?;
        ensure!(
            bytes <= self.size(),
            "Vulkan host buffer write exceeds capacity"
        );
        if bytes == offset {
            return Ok(());
        }
        self.map(|destination, range| {
            let mut destination = unsafe { destination.add(offset) };
            for part in parts {
                unsafe {
                    ptr::copy_nonoverlapping(part.as_ptr(), destination, part.len());
                    destination = destination.add(part.len());
                }
            }
            self.flush(range)
        })
    }

    pub fn read(&self) -> Result<Vec<u8>> {
        self.read_range(0..self.size())
    }

    pub fn read_range(&self, bytes: Range<usize>) -> Result<Vec<u8>> {
        ensure!(
            bytes.start <= bytes.end && bytes.end <= self.size(),
            "Vulkan host buffer read exceeds capacity"
        );
        let offset = bytes.start;
        let size = bytes.len();
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .context("allocate Vulkan readback bytes")?;
        self.map(|source, range| {
            if !self.coherent() {
                unsafe { self.0.gpu.device.invalidate_mapped_memory_ranges(&[range]) }?;
            }
            let mapped = unsafe { std::slice::from_raw_parts(source.add(offset), size) };
            bytes.extend_from_slice(mapped);
            Ok(bytes)
        })
    }

    fn coherent(&self) -> bool {
        self.0
            .flags
            .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
    }

    fn flush(&self, range: vk::MappedMemoryRange<'_>) -> Result<()> {
        if !self.coherent() {
            unsafe { self.0.gpu.device.flush_mapped_memory_ranges(&[range]) }?;
        }
        Ok(())
    }

    fn map<T>(
        &self,
        use_mapping: impl FnOnce(*mut u8, vk::MappedMemoryRange<'_>) -> Result<T>,
    ) -> Result<T> {
        let mapped = self.map_memory()?;
        let result = use_mapping(mapped, self.mapped_range());
        self.unmap_memory();
        result
    }

    fn map_memory(&self) -> Result<*mut u8> {
        // Mapping the whole allocation covers the atom-aligned range for noncoherent memory.
        let mapped = unsafe {
            self.0.gpu.device.map_memory(
                self.0.memory,
                0,
                vk::WHOLE_SIZE,
                vk::MemoryMapFlags::empty(),
            )?
        };
        Ok(mapped.cast())
    }

    fn mapped_range(&self) -> vk::MappedMemoryRange<'static> {
        vk::MappedMemoryRange::default()
            .memory(self.0.memory)
            .size(vk::WHOLE_SIZE)
    }

    fn unmap_memory(&self) {
        unsafe { self.0.gpu.device.unmap_memory(self.0.memory) };
    }
}

pub(crate) struct MappedHostBuffer {
    buffer: HostBuffer,
    mapped: *mut u8,
}

impl MappedHostBuffer {
    pub fn new(buffer: HostBuffer) -> Result<Self> {
        let mapped = buffer.map_memory()?;
        Ok(Self { buffer, mapped })
    }

    pub fn handle(&self) -> vk::Buffer {
        self.buffer.handle()
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() <= self.buffer.size(),
            "Vulkan host buffer write exceeds capacity"
        );
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), self.mapped, data.len()) };
        self.buffer.flush(self.buffer.mapped_range())
    }
}

impl Drop for MappedHostBuffer {
    fn drop(&mut self) {
        self.buffer.unmap_memory();
    }
}
