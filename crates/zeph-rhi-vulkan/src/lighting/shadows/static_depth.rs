use std::rc::Rc;

use anyhow::Result;
use ash::vk::{self, AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
use zeph_rhi::Usage;

use crate::{
    commands::{image_barrier, image_scope},
    context::{DEPTH_FORMAT, Gpu},
    image::Image,
    presentation::subresource,
};

const DEPTH: vk::ImageAspectFlags = vk::ImageAspectFlags::DEPTH;
type Scope = (Layout, Stage, Access);
const SOURCE: Scope = (
    Layout::TRANSFER_SRC_OPTIMAL,
    Stage::COPY,
    Access::TRANSFER_READ,
);
const DESTINATION: Scope = (
    Layout::TRANSFER_DST_OPTIMAL,
    Stage::COPY,
    Access::TRANSFER_WRITE,
);

pub(super) struct StaticDepth {
    pub image: Image,
    size: vk::Extent3D,
}

impl StaticDepth {
    fn usage() -> vk::ImageUsageFlags {
        vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC
    }

    pub(super) fn supported(gpu: &Gpu, extent: vk::Extent2D, live: vk::ImageUsageFlags) -> bool {
        [Self::usage(), live | vk::ImageUsageFlags::TRANSFER_DST]
            .into_iter()
            .all(|usage| {
                gpu.image_format_properties(DEPTH_FORMAT, usage)
                    .is_ok_and(|limits| {
                        limits.max_extent.width >= extent.width
                            && limits.max_extent.height >= extent.height
                            && limits.sample_counts.contains(vk::SampleCountFlags::TYPE_1)
                    })
            })
    }

    pub(super) fn new(gpu: Rc<Gpu>, extent: vk::Extent2D) -> Result<Self> {
        Ok(Self {
            image: Image::new(gpu, extent, DEPTH_FORMAT, Self::usage(), subresource(DEPTH))?,
            size: vk::Extent3D {
                width: extent.width,
                height: extent.height,
                depth: 1,
            },
        })
    }

    pub(super) fn begin_seed(&self, device: &ash::Device, cmd: vk::CommandBuffer) {
        let depth = image_scope(Some(Usage::DepthAttachment));
        let discard = (Layout::UNDEFINED, SOURCE.1 | depth.1, SOURCE.2 | depth.2);
        barrier(device, cmd, self.image.handle, discard, depth);
    }

    pub(super) fn end_seed(&self, device: &ash::Device, cmd: vk::CommandBuffer) {
        barrier(
            device,
            cmd,
            self.image.handle,
            image_scope(Some(Usage::DepthAttachment)),
            SOURCE,
        );
    }

    pub(super) fn restore(&self, device: &ash::Device, cmd: vk::CommandBuffer, live: vk::Image) {
        let attachment = image_scope(Some(Usage::DepthAttachment));
        barrier(device, cmd, live, attachment, DESTINATION);
        let subresource = vk::ImageSubresourceLayers::default()
            .layer_count(1)
            .aspect_mask(DEPTH);
        let region = vk::ImageCopy::default()
            .src_subresource(subresource)
            .dst_subresource(subresource)
            .extent(self.size);
        unsafe {
            device.cmd_copy_image(
                cmd,
                self.image.handle,
                SOURCE.0,
                live,
                DESTINATION.0,
                &[region],
            );
        }
        barrier(device, cmd, live, DESTINATION, attachment);
    }
}

fn barrier(device: &ash::Device, cmd: vk::CommandBuffer, image: vk::Image, from: Scope, to: Scope) {
    let barriers = [image_barrier(image, DEPTH)
        .old_layout(from.0)
        .src_stage_mask(from.1)
        .src_access_mask(from.2)
        .new_layout(to.0)
        .dst_stage_mask(to.1)
        .dst_access_mask(to.2)];
    let dependency = vk::DependencyInfo::default().image_memory_barriers(&barriers);
    unsafe { device.cmd_pipeline_barrier2(cmd, &dependency) };
}
