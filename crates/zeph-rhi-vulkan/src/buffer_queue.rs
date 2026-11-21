use std::{mem::ManuallyDrop, rc::Rc};

use anyhow::{Context, Result, bail, ensure};
use ash::{prelude::VkResult, vk};
use zeph_rhi::{
    BufferCopy, BufferDesc, BufferDevice, BufferHandle, BufferRole, BufferSlots, Options,
};

use crate::{
    buffer::{BufferMemory, HostBuffer},
    context::{Gpu, submission_retired},
};

pub struct VulkanBufferDevice {
    resources: ManuallyDrop<TransferResources>,
    gpu: Rc<Gpu>,
    failed: bool,
}

struct TransferResources {
    commands: TransferCommands,
    buffers: BufferSlots<TransferBuffer>,
}

impl VulkanBufferDevice {
    pub fn new(validation: bool) -> Result<Self> {
        let gpu = Rc::new(Gpu::new_headless(Options {
            validation,
            ..Options::default()
        })?);
        let commands = TransferCommands::new(gpu.clone())?;
        gpu.check_validation()?;
        Ok(Self {
            resources: ManuallyDrop::new(TransferResources {
                commands,
                buffers: BufferSlots::default(),
            }),
            gpu,
            failed: false,
        })
    }

    fn check_ready(&self) -> Result<()> {
        ensure!(
            !self.failed,
            "Vulkan buffer device must be recreated after a transfer error"
        );
        self.gpu.check_validation()
    }
}

impl BufferDevice for VulkanBufferDevice {
    fn adapter_name(&self) -> &str {
        &self.gpu.name
    }

    fn driver_info(&self) -> Option<&str> {
        Some(&self.gpu.driver_info)
    }

    fn create_buffer(&mut self, desc: BufferDesc) -> Result<BufferHandle> {
        self.check_ready()?;
        desc.validate()?;
        let buffer = TransferBuffer::new(self.gpu.clone(), desc)?;
        self.gpu.check_validation()?;
        Ok(self.resources.buffers.insert(desc, buffer))
    }

    fn write_upload(&mut self, handle: BufferHandle, bytes: &[u8]) -> Result<()> {
        self.check_ready()?;
        let buffers = &mut self.resources.buffers;
        buffers.validate_write(handle, bytes)?;
        let result = buffers.get(handle)?.host()?.write(&[bytes]);
        self.failed = result.is_err();
        result.context("write Vulkan upload buffer")?;
        self.gpu.check_validation()?;
        buffers.mark_written(handle);
        Ok(())
    }

    fn submit_copies(&mut self, copies: &[BufferCopy]) -> Result<()> {
        self.check_ready()?;
        let resources = &mut *self.resources;
        resources.buffers.validate_copies(copies)?;
        if copies.is_empty() {
            return Ok(());
        }
        let result = resources.commands.run(&resources.buffers, copies);
        self.failed = result.is_err();
        result?;
        self.gpu.check_validation()?;
        resources.buffers.mark_copied(copies);
        Ok(())
    }

    fn read_buffer(&mut self, handle: BufferHandle) -> Result<Vec<u8>> {
        self.check_ready()?;
        let bytes = self
            .resources
            .buffers
            .readable(handle)?
            .host()?
            .read()
            .context("read Vulkan readback buffer")?;
        self.gpu.check_validation()?;
        Ok(bytes)
    }

    fn destroy_buffer(&mut self, handle: BufferHandle) -> Result<()> {
        self.check_ready()?;
        drop(self.resources.buffers.remove(handle)?);
        self.gpu.check_validation()
    }
}

impl Drop for VulkanBufferDevice {
    fn drop(&mut self) {
        // Failed retirement leaves the command pool and buffers in use by the device.
        if submission_retired(self.resources.commands.retire()) {
            unsafe { ManuallyDrop::drop(&mut self.resources) };
        }
    }
}

enum TransferBuffer {
    Host(HostBuffer),
    Device(BufferMemory),
}

impl TransferBuffer {
    fn new(gpu: Rc<Gpu>, desc: BufferDesc) -> Result<Self> {
        use vk::{BufferUsageFlags as Usage, MemoryPropertyFlags as Memory};

        let result = match desc.role {
            BufferRole::Upload => {
                HostBuffer::new(gpu, desc.size, Usage::TRANSFER_SRC, Memory::HOST_COHERENT)
                    .map(Self::Host)
            }
            BufferRole::Readback => {
                HostBuffer::new(gpu, desc.size, Usage::TRANSFER_DST, Memory::HOST_CACHED)
                    .map(Self::Host)
            }
            BufferRole::Device => BufferMemory::new(
                gpu,
                desc.size,
                Usage::TRANSFER_SRC | Usage::TRANSFER_DST,
                Memory::DEVICE_LOCAL,
                Memory::empty(),
            )
            .map(Self::Device),
        };
        result.context("allocate Vulkan transfer buffer")
    }

    fn allocation(&self) -> &BufferMemory {
        match self {
            Self::Host(host) => host.allocation(),
            Self::Device(memory) => memory,
        }
    }

    fn host(&self) -> Result<&HostBuffer> {
        match self {
            Self::Host(host) => Ok(host),
            Self::Device(_) => bail!("Vulkan transfer buffer is not host accessible"),
        }
    }
}

struct TransferCommands {
    pool: vk::CommandPool,
    fence: vk::Fence,
    command: vk::CommandBuffer,
    unretired: bool,
    gpu: Rc<Gpu>,
}

impl TransferCommands {
    fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let mut transfer = Self {
            pool: vk::CommandPool::null(),
            fence: vk::Fence::null(),
            command: vk::CommandBuffer::null(),
            unretired: false,
            gpu,
        };
        let device = &transfer.gpu.device;
        let info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(transfer.gpu.queue_family)
            .flags(vk::CommandPoolCreateFlags::TRANSIENT);
        transfer.pool = unsafe { device.create_command_pool(&info, None) }
            .context("create Vulkan transfer command pool")?;
        let allocation = vk::CommandBufferAllocateInfo::default()
            .command_pool(transfer.pool)
            .command_buffer_count(1);
        transfer.command = unsafe { device.allocate_command_buffers(&allocation) }
            .context("allocate Vulkan transfer command buffer")?[0];
        transfer.fence = unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) }
            .context("create Vulkan transfer fence")?;
        Ok(transfer)
    }

    fn run(&mut self, buffers: &BufferSlots<TransferBuffer>, copies: &[BufferCopy]) -> Result<()> {
        self.record(buffers, copies)
            .context("record Vulkan buffer copies")?;
        let commands = [self.command];
        let info = vk::SubmitInfo::default().command_buffers(&commands);
        let device = &self.gpu.device;
        unsafe { device.reset_fences(&[self.fence]) }.context("reset Vulkan transfer fence")?;
        let submitted = unsafe { device.queue_submit(self.gpu.queue, &[info], self.fence) };
        let retired = match submitted {
            Ok(()) => self.gpu.wait_submission(self.fence),
            Err(
                vk::Result::ERROR_DEVICE_LOST
                | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                | vk::Result::ERROR_OUT_OF_HOST_MEMORY,
            ) => return submitted.context("submit Vulkan buffer copies"),
            Err(_) => self.gpu.recover_submission(self.fence),
        };
        self.unretired = !submission_retired(retired);
        retired.context("retire Vulkan buffer copies")?;
        submitted.context("submit Vulkan buffer copies")
    }

    fn record(&self, buffers: &BufferSlots<TransferBuffer>, copies: &[BufferCopy]) -> Result<()> {
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};

        let device = &self.gpu.device;
        let info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe {
            device.reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())?;
            device.begin_command_buffer(self.command, &info)?;
        }
        // This dependency includes earlier command buffers submitted to the same queue.
        let between_copies = [vk::MemoryBarrier2::default()
            .src_stage_mask(Stage::COPY)
            .src_access_mask(Access::TRANSFER_WRITE)
            .dst_stage_mask(Stage::COPY)
            .dst_access_mask(Access::TRANSFER_READ | Access::TRANSFER_WRITE)];
        let copy_dependency = vk::DependencyInfo::default().memory_barriers(&between_copies);
        for copy in copies {
            let source = buffers.get(copy.source)?.allocation();
            let destination = buffers.get(copy.destination)?.allocation();
            let region = vk::BufferCopy::default().size(source.size as u64);
            unsafe {
                device.cmd_pipeline_barrier2(self.command, &copy_dependency);
                device.cmd_copy_buffer(self.command, source.handle, destination.handle, &[region]);
            }
        }
        let host_visibility = [vk::MemoryBarrier2::default()
            .src_stage_mask(Stage::COPY)
            .src_access_mask(Access::TRANSFER_WRITE)
            .dst_stage_mask(Stage::HOST)
            .dst_access_mask(Access::HOST_READ)];
        unsafe {
            device.cmd_pipeline_barrier2(
                self.command,
                &vk::DependencyInfo::default().memory_barriers(&host_visibility),
            );
            device.end_command_buffer(self.command)?;
        }
        Ok(())
    }

    fn retire(&self) -> VkResult<()> {
        if self.unretired {
            self.gpu.recover_submission(self.fence)
        } else {
            Ok(())
        }
    }
}

impl Drop for TransferCommands {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_command_pool(self.pool, None);
            self.gpu.device.destroy_fence(self.fence, None);
        }
    }
}
