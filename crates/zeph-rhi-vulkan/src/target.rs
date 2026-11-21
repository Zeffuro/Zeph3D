use ash::vk;
use zeph_rhi::{Transition, Usage};

use crate::{
    buffer::HostBuffer,
    commands::{image_barrier, image_scope},
    multisample::RasterTargets,
    pipeline::BasicPipelines,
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
    pub color: vk::Image,
    pub color_view: vk::ImageView,
    pub raster: &'a RasterTargets,
    pub pipelines: &'a BasicPipelines,
    pub destination: Destination<'a>,
}

impl DrawTarget<'_> {
    pub fn offscreen(self) -> bool {
        !matches!(self.destination, Destination::Present(_))
    }

    pub fn image_transition(self, transition: &Transition) -> vk::ImageMemoryBarrier2<'static> {
        let depth = transition.after == Usage::DepthAttachment;
        if depth {
            transition_image(
                self.raster.depth.handle,
                vk::ImageAspectFlags::DEPTH,
                transition,
                true,
            )
        } else {
            transition_image(
                self.color,
                vk::ImageAspectFlags::COLOR,
                transition,
                self.offscreen(),
            )
        }
    }

    pub fn copy_to_host(self, device: &ash::Device, cmd: vk::CommandBuffer) {
        let Destination::Readback(buffer) = self.destination else {
            return;
        };
        let copy = vk::BufferImageCopy::default()
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1),
            )
            .image_extent(vk::Extent3D {
                width: self.extent.width,
                height: self.extent.height,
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
                self.color,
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
