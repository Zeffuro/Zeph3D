use std::{io::Cursor, mem::ManuallyDrop, rc::Rc, time::Instant};

use anyhow::{Result, ensure};
use ash::vk;
use zeph_rhi::{
    AntiAliasing, Options, Usage,
    render_bench::{Sample, UNIFORM_SIZE, UNIFORM_STRIDE, Workload},
};

use crate::{
    buffer::HostBuffer,
    commands::{image_barrier, image_scope},
    context::{Gpu, submission_retired},
    image::Image,
    pipeline::{Blend, Graphics, Pipeline},
    presentation::subresource,
    target::{copy_color_to_host, fullscreen_attachment},
};

const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const COLOR: vk::ImageAspectFlags = vk::ImageAspectFlags::COLOR;
const UNIFORM: vk::DescriptorType = vk::DescriptorType::UNIFORM_BUFFER;

pub struct VulkanRenderBench {
    workload: Workload,
    extent: vk::Extent2D,
    resources: ManuallyDrop<Resources>,
    pending: bool,
    gpu: Rc<Gpu>,
}

struct Resources {
    objects: Objects,
    color: Image,
    uniforms: HostBuffer,
    readback: HostBuffer,
    layouts: Vec<vk::DescriptorSetLayout>,
    descriptors: Vec<vk::DescriptorBufferInfo>,
}

struct Objects {
    gpu: Rc<Gpu>,
    handles: Handles,
}

#[derive(Default)]
struct Handles {
    bindings: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    layout: vk::PipelineLayout,
    shader: vk::ShaderModule,
    pipeline: vk::Pipeline,
    commands: vk::CommandPool,
    render: vk::CommandBuffer,
    copy: vk::CommandBuffer,
    fence: vk::Fence,
}

impl VulkanRenderBench {
    pub fn new(workload: Workload, validation: bool) -> Result<Self> {
        let gpu = Rc::new(Gpu::new_headless(Options {
            validation,
            ..Default::default()
        })?);
        ensure!(
            UNIFORM_STRIDE
                .is_multiple_of(gpu.physical_limits().min_uniform_buffer_offset_alignment),
            "Vulkan benchmark uniform alignment exceeds the shared stride"
        );
        let size = workload.extent();
        let extent = vk::Extent2D {
            width: size.width,
            height: size.height,
        };
        let color = Image::new(
            gpu.clone(),
            extent,
            FORMAT,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
            subresource(COLOR),
        )?;
        let bytes = workload.uniform_bytes();
        let uniforms = HostBuffer::new(
            gpu.clone(),
            bytes.len(),
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        uniforms.write(&[&bytes])?;
        let readback = HostBuffer::new(
            gpu.clone(),
            (size.width * size.height * 4) as usize,
            vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::HOST_CACHED,
        )?;
        let objects = Objects::new(gpu.clone(), workload.draws())?;
        let layouts = vec![objects.handles.bindings; workload.draws() as usize];
        let descriptors = vec![
            vk::DescriptorBufferInfo::default().range(UNIFORM_SIZE);
            workload.draws() as usize
        ];
        gpu.check_validation()?;
        Ok(Self {
            workload,
            extent,
            pending: false,
            gpu,
            resources: ManuallyDrop::new(Resources {
                objects,
                color,
                uniforms,
                readback,
                layouts,
                descriptors,
            }),
        })
    }

    pub fn adapter(&self) -> (&str, &str) {
        (&self.gpu.name, &self.gpu.driver_info)
    }

    pub fn sample(&mut self, rotation: u32, verify: bool) -> Result<(Sample, Option<Vec<u8>>)> {
        ensure!(
            !self.pending,
            "Vulkan render benchmark has an unretired submission"
        );
        let device = &self.gpu.device;
        let resources = &mut *self.resources;
        let objects = &mut resources.objects.handles;
        unsafe {
            device.reset_command_pool(objects.commands, vk::CommandPoolResetFlags::empty())?;
            device.reset_descriptor_pool(objects.pool, vk::DescriptorPoolResetFlags::empty())?;
            device.destroy_pipeline(objects.pipeline, None);
        }
        objects.pipeline = vk::Pipeline::null();

        let start = Instant::now();
        objects.pipeline = Pipeline::create_handle(
            device,
            objects.layout,
            objects.shader,
            &Graphics {
                shader: &[],
                vertex: c"vs_main",
                fragment: Some(c"fs_main"),
                input: Default::default(),
                colors: &[FORMAT],
                depth: false,
                blend: Blend::Replace,
                anti_aliasing: AntiAliasing::Off,
            },
            false,
        )?;
        let pipeline_ns = start.elapsed().as_nanos().try_into()?;

        let start = Instant::now();
        let bindings = resources.bind(device, self.workload, rotation)?;
        let bindings_ns = start.elapsed().as_nanos().try_into()?;

        let start = Instant::now();
        resources.record(device, self.extent, &bindings)?;
        let recording_ns = start.elapsed().as_nanos().try_into()?;

        let pixels = if verify {
            Some(self.read_pixels()?)
        } else {
            None
        };
        self.gpu.check_validation()?;
        Ok((
            Sample {
                pipeline_ns,
                bindings_ns,
                recording_ns,
            },
            pixels,
        ))
    }

    fn read_pixels(&mut self) -> Result<Vec<u8>> {
        let device = &self.gpu.device;
        let resources = &*self.resources;
        let handles = &resources.objects.handles;
        begin(device, handles.copy)?;
        resources.transition(
            device,
            handles.copy,
            Some(Usage::ColorAttachment),
            Usage::TransferSource,
        );
        copy_color_to_host(
            device,
            handles.copy,
            resources.color.handle,
            self.extent,
            &resources.readback,
        );
        unsafe {
            device.end_command_buffer(handles.copy)?;
            device.reset_fences(&[handles.fence])?;
        }
        let commands = [handles.render, handles.copy];
        let submit = unsafe {
            device.queue_submit(
                self.gpu.queue,
                &[vk::SubmitInfo::default().command_buffers(&commands)],
                handles.fence,
            )
        };
        self.pending = !matches!(
            submit,
            Err(vk::Result::ERROR_DEVICE_LOST
                | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                | vk::Result::ERROR_OUT_OF_HOST_MEMORY)
        );
        submit?;
        let wait = self.gpu.wait_submission(handles.fence);
        self.pending = !submission_retired(wait);
        wait?;
        resources.readback.read()
    }
}

impl Drop for VulkanRenderBench {
    fn drop(&mut self) {
        if !self.pending
            || submission_retired(
                self.gpu
                    .recover_submission(self.resources.objects.handles.fence),
            )
        {
            unsafe { ManuallyDrop::drop(&mut self.resources) };
        }
    }
}

impl Resources {
    fn bind(
        &mut self,
        device: &ash::Device,
        workload: Workload,
        rotation: u32,
    ) -> Result<Vec<vk::DescriptorSet>> {
        let sets = unsafe {
            device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(self.objects.handles.pool)
                    .set_layouts(&self.layouts),
            )
        }?;
        let uniform = self.uniforms.handle();
        for (index, descriptor) in self.descriptors.iter_mut().enumerate() {
            descriptor.buffer = uniform;
            descriptor.offset = workload.offset(index as u32, rotation);
        }
        let writes: Vec<_> = sets
            .iter()
            .zip(&self.descriptors)
            .map(|(&set, descriptor)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(0)
                    .descriptor_type(UNIFORM)
                    .buffer_info(std::slice::from_ref(descriptor))
            })
            .collect();
        unsafe { device.update_descriptor_sets(&writes, &[]) };
        Ok(sets)
    }

    fn record(
        &self,
        device: &ash::Device,
        extent: vk::Extent2D,
        bindings: &[vk::DescriptorSet],
    ) -> Result<()> {
        let handles = &self.objects.handles;
        let cmd = handles.render;
        begin(device, cmd)?;
        self.transition(device, cmd, None, Usage::ColorAttachment);
        let area = vk::Rect2D::default().extent(extent);
        let colors = [fullscreen_attachment(self.color.view)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue { float32: [0.0; 4] },
            })];
        let render = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&colors);
        let viewport = vk::Viewport::default()
            .width(extent.width as f32)
            .height(extent.height as f32)
            .max_depth(1.0);
        unsafe {
            device.cmd_begin_rendering(cmd, &render);
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, handles.pipeline);
            for (index, &binding) in bindings.iter().enumerate() {
                let (x, y) = Workload::coordinate(index as u32);
                let pixel = vk::Rect2D::default()
                    .offset(vk::Offset2D {
                        x: x as i32,
                        y: y as i32,
                    })
                    .extent(vk::Extent2D {
                        width: 1,
                        height: 1,
                    });
                device.cmd_set_scissor(cmd, 0, &[pixel]);
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::GRAPHICS,
                    handles.layout,
                    0,
                    &[binding],
                    &[],
                );
                device.cmd_draw(cmd, 3, 1, 0, 0);
            }
            device.cmd_end_rendering(cmd);
            device.end_command_buffer(cmd)?;
        }
        Ok(())
    }

    fn transition(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        before: Option<Usage>,
        after: Usage,
    ) {
        let (old, mut source, mut read) = image_scope(before);
        if before.is_none() {
            source = vk::PipelineStageFlags2::COPY;
            read = vk::AccessFlags2::TRANSFER_READ;
        }
        let (new, dest, access) = image_scope(Some(after));
        let barriers = [image_barrier(self.color.handle, COLOR)
            .old_layout(old)
            .new_layout(new)
            .src_stage_mask(source)
            .src_access_mask(read)
            .dst_stage_mask(dest)
            .dst_access_mask(access)];
        unsafe {
            device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&barriers),
            )
        };
    }
}

fn begin(device: &ash::Device, command: vk::CommandBuffer) -> ash::prelude::VkResult<()> {
    unsafe {
        device.begin_command_buffer(
            command,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )
    }
}

impl Objects {
    fn new(gpu: Rc<Gpu>, draws: u32) -> Result<Self> {
        let mut result = Self {
            gpu,
            handles: Handles::default(),
        };
        let handles = &mut result.handles;
        let device = &result.gpu.device;
        let entries = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(UNIFORM)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let sizes = [vk::DescriptorPoolSize::default()
            .ty(UNIFORM)
            .descriptor_count(draws)];
        let code = ash::util::read_spv(&mut Cursor::new(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/render_bench.spv"
        ))))?;
        unsafe {
            handles.bindings = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&entries),
                None,
            )?;
            handles.pool = device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(draws)
                    .pool_sizes(&sizes),
                None,
            )?;
            handles.layout = device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&[handles.bindings]),
                None,
            )?;
            handles.shader = device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
            handles.commands = device.create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(result.gpu.queue_family)
                    .flags(vk::CommandPoolCreateFlags::TRANSIENT),
                None,
            )?;
            let commands = device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(handles.commands)
                    .command_buffer_count(2),
            )?;
            handles.render = commands[0];
            handles.copy = commands[1];
            handles.fence = device.create_fence(&Default::default(), None)?;
        }
        Ok(result)
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        let handles = &self.handles;
        unsafe {
            device.destroy_command_pool(handles.commands, None);
            device.destroy_fence(handles.fence, None);
            device.destroy_pipeline(handles.pipeline, None);
            device.destroy_shader_module(handles.shader, None);
            device.destroy_pipeline_layout(handles.layout, None);
            device.destroy_descriptor_pool(handles.pool, None);
            device.destroy_descriptor_set_layout(handles.bindings, None);
        }
    }
}
