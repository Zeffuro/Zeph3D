use ash::vk;
use zeph_rhi::{FrameOutput, Transition, Usage};

use crate::{
    ascii::AsciiOutput,
    buffer::HostBuffer,
    commands::{image_barrier, image_scope},
    multisample::RasterTargets,
    pipeline::BasicPipelines,
    screen_overlay::Overlay,
};

#[derive(Clone, Copy)]
pub(crate) enum Destination<'a> {
    Present(vk::Semaphore),
    Readback(&'a HostBuffer),
    Retain,
}

#[derive(Clone, Copy)]
pub(crate) struct DrawTarget<'a> {
    pub extent: vk::Extent2D,
    pub format: vk::SurfaceFormatKHR,
    pub color: vk::Image,
    pub color_view: vk::ImageView,
    pub raster: &'a RasterTargets,
    pub pipelines: &'a BasicPipelines,
    pub destination: Destination<'a>,
    pub ascii: Option<AsciiOutput<'a>>,
    pub overlay: Option<&'a Overlay>,
}

pub(crate) fn fullscreen_attachment(view: vk::ImageView) -> vk::RenderingAttachmentInfo<'static> {
    vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::DONT_CARE)
        .store_op(vk::AttachmentStoreOp::STORE)
}

pub(crate) fn needs_srgb_encoding(format: vk::SurfaceFormatKHR) -> bool {
    format.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR && !is_srgb(format.format)
}

pub(crate) fn is_srgb(format: vk::Format) -> bool {
    matches!(
        format,
        vk::Format::B8G8R8A8_SRGB
            | vk::Format::R8G8B8A8_SRGB
            | vk::Format::A8B8G8R8_SRGB_PACK32
            | vk::Format::R8G8B8_SRGB
            | vk::Format::B8G8R8_SRGB
    )
}

impl DrawTarget<'_> {
    pub fn record_overlay(self, device: &ash::Device, cmd: vk::CommandBuffer) {
        if let Some(overlay) = self.overlay {
            let (image, view, extent) = self
                .ascii
                .map_or((self.color, self.color_view, self.extent), |ascii| {
                    (ascii.image, ascii.view, ascii.extent)
                });
            overlay.record(device, cmd, image, view, extent);
        }
    }

    pub fn frame_output(self) -> FrameOutput {
        let output = match self.destination {
            Destination::Present(_) => FrameOutput::Surface,
            Destination::Readback(_) => FrameOutput::Readback,
            Destination::Retain => FrameOutput::Color,
        };
        self.ascii
            .map_or(output, |ascii| output.ascii(ascii.pass.source))
    }

    pub fn samples_depth(self) -> bool {
        self.frame_output().samples_ascii_depth()
    }

    pub fn offscreen(self) -> bool {
        !matches!(self.destination, Destination::Present(_))
    }

    pub fn image_transition(self, transition: &Transition) -> vk::ImageMemoryBarrier2<'static> {
        let depth = matches!(transition.after, Usage::DepthAttachment | Usage::DepthTest);
        if depth {
            self.depth_transition(transition)
        } else {
            transition_image(
                self.ascii.map_or(self.color, |output| output.image),
                vk::ImageAspectFlags::COLOR,
                transition,
                self.offscreen(),
            )
        }
    }

    pub fn depth_transition(self, transition: &Transition) -> vk::ImageMemoryBarrier2<'static> {
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};
        let mut barrier = transition_image(
            self.raster.depth.handle,
            vk::ImageAspectFlags::DEPTH,
            transition,
            true,
        );
        if self.samples_depth() {
            if transition.before.is_none() {
                barrier.src_stage_mask |= Stage::FRAGMENT_SHADER;
                barrier.src_access_mask |= Access::SHADER_SAMPLED_READ;
            } else if transition.after == Usage::Sampled {
                barrier.src_stage_mask |= Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS;
                barrier.src_access_mask |= Access::DEPTH_STENCIL_ATTACHMENT_WRITE;
            }
        }
        barrier
    }

    pub fn ascii_transition(self, transition: &Transition) -> vk::ImageMemoryBarrier2<'static> {
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};
        let barrier = transition_image(self.color, vk::ImageAspectFlags::COLOR, transition, false);
        if transition.before.is_none() {
            barrier
                .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT | Stage::FRAGMENT_SHADER)
                .src_access_mask(Access::COLOR_ATTACHMENT_WRITE | Access::SHADER_SAMPLED_READ)
        } else {
            barrier
        }
    }

    pub fn copy_to_host(self, device: &ash::Device, cmd: vk::CommandBuffer) {
        let Destination::Readback(buffer) = self.destination else {
            return;
        };
        let (image, extent) = self.ascii.map_or((self.color, self.extent), |ascii| {
            (ascii.image, ascii.extent)
        });
        copy_color_to_host(device, cmd, image, extent, buffer);
    }
}

pub(crate) fn copy_color_to_host(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    extent: vk::Extent2D,
    buffer: &HostBuffer,
) {
    let copy = vk::BufferImageCopy::default()
        .image_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1),
        )
        .image_extent(vk::Extent3D {
            width: extent.width,
            height: extent.height,
            depth: 1,
        });
    let ready = vk::BufferMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::COPY)
        .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::HOST)
        .dst_access_mask(vk::AccessFlags2::HOST_READ)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .buffer(buffer.handle())
        .size(vk::WHOLE_SIZE);
    unsafe {
        device.cmd_copy_image_to_buffer(
            cmd,
            image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            buffer.handle(),
            &[copy],
        );
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().buffer_memory_barriers(&[ready]),
        );
    }
}

pub(crate) fn transition_image(
    image: vk::Image,
    aspect: vk::ImageAspectFlags,
    transition: &Transition,
    reused: bool,
) -> vk::ImageMemoryBarrier2<'static> {
    let (old_layout, mut src_stage, mut src_access) = image_scope(transition.before);
    let (layout, dst_stage, dst_access) = image_scope(Some(transition.after));
    if reused && transition.before.is_none() {
        // Discarding an attachment does not order its layout change after earlier accesses.
        src_stage |= dst_stage;
        if aspect == vk::ImageAspectFlags::DEPTH {
            src_access |= vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE;
        } else {
            src_access |= vk::AccessFlags2::COLOR_ATTACHMENT_WRITE;
            src_stage |= vk::PipelineStageFlags2::COPY;
            src_access |= vk::AccessFlags2::TRANSFER_READ;
        }
    }
    image_barrier(image, aspect)
        .old_layout(old_layout)
        .new_layout(layout)
        .src_stage_mask(src_stage)
        .src_access_mask(src_access)
        .dst_stage_mask(dst_stage)
        .dst_access_mask(dst_access)
}
