use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    Frame, MAX_VERTICES, OffscreenStage, PresentationStage, TEXTURE_SET, TextureSlots, Transition,
    Usage, Vertex, offscreen_steps, presentation_steps,
};

use crate::{
    buffer::HostBuffer,
    context::{Gpu, submission_retired},
    lighting::Lighting,
    multisample,
    presentation::subresource,
    target::{Destination, DrawTarget},
    texture::Texture,
    wsi::WsiSubmission,
};

enum Submission {
    Idle,
    Pending,
    Indeterminate,
}

pub(crate) const LIGHTING_PASSES: usize = 3;
const TIMESTAMP_COUNT: u32 = (LIGHTING_PASSES * 2) as u32;

#[derive(Clone, Copy)]
pub(crate) struct PassTimer<'a> {
    device: &'a ash::Device,
    cmd: vk::CommandBuffer,
    pool: vk::QueryPool,
}

impl PassTimer<'_> {
    pub fn start(self, pass: u32) {
        self.mark(vk::PipelineStageFlags2::TOP_OF_PIPE, pass * 2);
    }

    pub fn end(self, pass: u32) {
        self.mark(vk::PipelineStageFlags2::BOTTOM_OF_PIPE, pass * 2 + 1);
    }

    fn mark(self, stage: vk::PipelineStageFlags2, query: u32) {
        if self.pool != vk::QueryPool::null() {
            unsafe {
                self.device
                    .cmd_write_timestamp2(self.cmd, stage, self.pool, query)
            };
        }
    }
}

pub(crate) struct Commands {
    pub acquire: vk::Fence,
    acquire_submission: WsiSubmission,
    fence: vk::Fence,
    submission: Submission,
    vertices: HostBuffer,
    pool: vk::CommandPool,
    command: vk::CommandBuffer,
    timestamps: vk::QueryPool,
    timed_passes: usize,
    gpu: Rc<Gpu>,
}

impl Commands {
    pub fn new(gpu: Rc<Gpu>, timing: bool) -> Result<Self> {
        let mut frame = Self {
            acquire: vk::Fence::null(),
            acquire_submission: WsiSubmission::Idle,
            fence: vk::Fence::null(),
            submission: Submission::Idle,
            vertices: HostBuffer::new(
                gpu.clone(),
                MAX_VERTICES * size_of::<Vertex>(),
                vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?,
            pool: vk::CommandPool::null(),
            command: vk::CommandBuffer::null(),
            timestamps: vk::QueryPool::null(),
            timed_passes: 0,
            gpu,
        };
        let device = &frame.gpu.device;
        unsafe {
            frame.acquire = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            frame.fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            frame.pool = device.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(frame.gpu.queue_family),
                None,
            )?;
            frame.command = device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(frame.pool)
                    .command_buffer_count(1),
            )?[0];
            if timing {
                frame.timestamps = device.create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(TIMESTAMP_COUNT),
                    None,
                )?;
            }
        }
        Ok(frame)
    }

    pub fn wait(&mut self) -> Result<()> {
        self.wait_submission()
            .context("wait for Vulkan render submission")
    }

    pub fn wait_submission(&mut self) -> ash::prelude::VkResult<()> {
        let result = match self.submission {
            Submission::Idle => return Ok(()),
            Submission::Pending => self.gpu.wait_submission(self.fence),
            Submission::Indeterminate => self.gpu.recover_submission(self.fence),
        };
        self.submission = if submission_retired(result) {
            Submission::Idle
        } else {
            Submission::Indeterminate
        };
        result
    }

    pub fn on_acquire(&mut self) {
        self.acquire_submission = WsiSubmission::Pending;
    }

    pub fn retire_acquire(&mut self) -> ash::prelude::VkResult<()> {
        self.acquire_submission.retire(&self.gpu, self.acquire)
    }

    pub fn wait_acquire(&mut self) -> Result<()> {
        self.retire_acquire()?;
        unsafe { self.gpu.device.reset_fences(&[self.acquire]) }?;
        Ok(())
    }

    pub fn render(
        &mut self,
        target: DrawTarget<'_>,
        frame: Frame<'_>,
        textures: &TextureSlots<Texture>,
        lighting: Option<&mut Lighting>,
    ) -> Result<()> {
        self.timed_passes = if frame.lighting.is_some() {
            LIGHTING_PASSES
        } else {
            1
        };
        if frame.lighting.is_some() {
            let lighting = lighting.context("lighting resources were not prepared")?;
            self.begin()?;
            lighting.record(self.command, target, frame, self.timer());
            self.submit(target.destination)?;
            lighting.on_submit();
        } else {
            self.vertices
                .write(&[bytemuck::cast_slice(frame.vertices)])?;
            self.begin()?;
            self.record_basic(target, frame, textures);
            self.submit(target.destination)?;
        }
        Ok(())
    }

    fn timer(&self) -> PassTimer<'_> {
        PassTimer {
            device: &self.gpu.device,
            cmd: self.command,
            pool: self.timestamps,
        }
    }

    fn begin(&self) -> Result<()> {
        let device = &self.gpu.device;
        unsafe {
            device.reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())?;
            device.begin_command_buffer(
                self.command,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
        }
        if self.timestamps != vk::QueryPool::null() {
            unsafe {
                device.cmd_reset_query_pool(self.command, self.timestamps, 0, TIMESTAMP_COUNT)
            };
        }
        Ok(())
    }

    fn record_basic(
        &self,
        target: DrawTarget<'_>,
        frame: Frame<'_>,
        textures: &TextureSlots<Texture>,
    ) {
        if target.offscreen() {
            for (stage, transitions) in offscreen_steps(frame.is_textured(), false) {
                match stage {
                    OffscreenStage::Draw => {
                        self.transition(target, transitions);
                        self.record_draw(target, frame, textures);
                    }
                    OffscreenStage::Readback
                        if matches!(target.destination, Destination::Readback(_)) =>
                    {
                        self.transition(target, transitions);
                        target.copy_to_host(&self.gpu.device, self.command);
                    }
                    OffscreenStage::Readback => {}
                    OffscreenStage::Cull => unreachable!("Vulkan CPU culling has already run"),
                }
            }
        } else {
            for (stage, transitions) in presentation_steps(frame.is_textured(), false) {
                self.transition(target, transitions);
                if stage == PresentationStage::Draw {
                    self.record_draw(target, frame, textures);
                }
            }
        }
    }

    fn transition(&self, target: DrawTarget<'_>, transitions: &[Transition]) {
        let mut barriers = [vk::ImageMemoryBarrier2::default(); 3];
        let mut count = 0;
        for transition in transitions {
            if transition.after != Usage::TransferDestination {
                barriers[count] = target.image_transition(transition);
                count += 1;
                if transition.after == Usage::ColorAttachment
                    && let Some(color) = &target.raster.multisampled_color
                {
                    barriers[count] = multisample::color_barrier(color);
                    count += 1;
                }
            }
        }
        unsafe {
            self.gpu.device.cmd_pipeline_barrier2(
                self.command,
                &vk::DependencyInfo::default().image_memory_barriers(&barriers[..count]),
            );
        }
    }

    fn record_draw(
        &self,
        target: DrawTarget<'_>,
        frame: Frame<'_>,
        textures: &TextureSlots<Texture>,
    ) {
        let device = &self.gpu.device;
        let cmd = self.command;
        let colors = [multisample::color_attachment(
            target.color_view,
            target.raster.multisampled_color.as_ref(),
            frame.clear,
        )];
        let depth = multisample::depth_attachment(
            target.raster.depth.view,
            vk::AttachmentStoreOp::DONT_CARE,
        );
        let area = vk::Rect2D::default().extent(target.extent);
        let rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&colors)
            .depth_attachment(&depth);
        let viewport = vk::Viewport::default()
            .width(target.extent.width as f32)
            .height(target.extent.height as f32)
            .max_depth(1.0);

        let timer = self.timer();
        timer.start(0);
        unsafe {
            device.cmd_begin_rendering(cmd, &rendering);
            if !frame.draws.is_empty() {
                device.cmd_set_viewport(cmd, 0, &[viewport]);
                device.cmd_set_scissor(cmd, 0, &[area]);
                device.cmd_bind_vertex_buffers(cmd, 0, &[self.vertices.handle()], &[0]);
            }
            for draw in frame.draws {
                if let Some(texture) = draw.texture {
                    let texture = textures
                        .get(texture)
                        .expect("draw texture handle was validated");
                    let pipeline = &target.pipelines.texture;
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        pipeline.layout,
                        TEXTURE_SET,
                        &[texture.descriptors],
                        &[],
                    );
                } else {
                    device.cmd_bind_pipeline(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        target.pipelines.color.handle,
                    );
                }
                device.cmd_draw(cmd, draw.vertex_count, 1, draw.first_vertex, 0);
            }
            device.cmd_end_rendering(cmd);
        }
        timer.end(0);
    }

    fn submit(&mut self, destination: Destination<'_>) -> Result<()> {
        let device = &self.gpu.device;
        unsafe {
            device.end_command_buffer(self.command)?;
            device.reset_fences(&[self.fence])?;
            let signal = match destination {
                Destination::Present(signal) => Some(signal),
                _ => None,
            };
            let commands = [self.command];
            let submission = vk::SubmitInfo::default()
                .signal_semaphores(signal.as_slice())
                .command_buffers(&commands);
            let result = device.queue_submit(self.gpu.queue, &[submission], self.fence);
            self.submission = match result {
                Ok(()) => Submission::Pending,
                Err(
                    vk::Result::ERROR_DEVICE_LOST
                    | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                    | vk::Result::ERROR_OUT_OF_HOST_MEMORY,
                ) => Submission::Idle,
                Err(_) => Submission::Indeterminate,
            };
            result?;
        }
        Ok(())
    }

    pub fn elapsed_ns(&mut self) -> Result<Option<f64>> {
        Ok(self
            .elapsed_passes()?
            .map(|passes| passes.into_iter().sum()))
    }

    pub fn elapsed_passes(&mut self) -> Result<Option<[f64; LIGHTING_PASSES]>> {
        if self.timestamps == vk::QueryPool::null() {
            return Ok(None);
        }
        self.wait()?;
        let mut ticks = [[0_u64; 2]; LIGHTING_PASSES];
        let queries = ticks[..self.timed_passes].as_flattened_mut();
        unsafe {
            self.gpu.device.get_query_pool_results(
                self.timestamps,
                0,
                queries,
                vk::QueryResultFlags::TYPE_64,
            )
        }
        .context("read Vulkan GPU timestamps")?;
        let mask = u64::MAX >> (64 - self.gpu.timestamp_bits);
        Ok(Some(ticks.map(|[start, end]| {
            (end.wrapping_sub(start) & mask) as f64 * self.gpu.timestamp_period
        })))
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            device.destroy_query_pool(self.timestamps, None);
            device.destroy_command_pool(self.pool, None);
            device.destroy_fence(self.fence, None);
            device.destroy_fence(self.acquire, None);
        }
    }
}

pub(crate) fn image_barrier(
    image: vk::Image,
    aspect: vk::ImageAspectFlags,
) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(subresource(aspect))
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
}

pub(crate) fn image_scope(
    usage: Option<Usage>,
) -> (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2) {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
    match usage {
        None => (Layout::UNDEFINED, Stage::NONE, Access::NONE),
        Some(Usage::ColorAttachment) => (
            Layout::COLOR_ATTACHMENT_OPTIMAL,
            Stage::COLOR_ATTACHMENT_OUTPUT,
            Access::COLOR_ATTACHMENT_WRITE,
        ),
        Some(Usage::DepthAttachment) => (
            Layout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS,
            Access::DEPTH_STENCIL_ATTACHMENT_READ | Access::DEPTH_STENCIL_ATTACHMENT_WRITE,
        ),
        Some(Usage::Sampled) => (
            Layout::SHADER_READ_ONLY_OPTIMAL,
            Stage::FRAGMENT_SHADER,
            Access::SHADER_SAMPLED_READ,
        ),
        Some(Usage::TransferSource) => (
            Layout::TRANSFER_SRC_OPTIMAL,
            Stage::COPY,
            Access::TRANSFER_READ,
        ),
        Some(Usage::Present) => (Layout::PRESENT_SRC_KHR, Stage::NONE, Access::NONE),
        Some(other) => unreachable!("invalid built-in presentation usage: {other:?}"),
    }
}
