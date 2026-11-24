use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::AntiAliasing;

use crate::{
    commands::image_barrier,
    context::{DEPTH_FORMAT, Gpu},
    fxaa,
    image::Image,
    presentation::subresource,
};

pub(crate) const HDR_FORMAT: vk::Format = vk::Format::R16G16B16A16_SFLOAT;
const COLOR_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::COLOR_ATTACHMENT;
const DEPTH_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;

pub(crate) fn samples(mode: AntiAliasing) -> vk::SampleCountFlags {
    match mode {
        AntiAliasing::Off | AntiAliasing::Fxaa | AntiAliasing::Taa => vk::SampleCountFlags::TYPE_1,
        AntiAliasing::Msaa4x => vk::SampleCountFlags::TYPE_4,
    }
}

pub(crate) fn negotiate(
    gpu: &Gpu,
    format: vk::Format,
    extent: vk::Extent2D,
    requested: AntiAliasing,
) -> Result<AntiAliasing> {
    negotiate_with_depth_sampling(gpu, format, extent, requested, false)
}

pub(crate) fn negotiate_with_depth_sampling(
    gpu: &Gpu,
    format: vk::Format,
    extent: vk::Extent2D,
    requested: AntiAliasing,
    sampled_depth: bool,
) -> Result<AntiAliasing> {
    if requested == AntiAliasing::Fxaa {
        return Ok(if fxaa::supported(gpu, format, extent)? {
            AntiAliasing::Fxaa
        } else {
            AntiAliasing::Off
        });
    }
    let msaa = vk::SampleCountFlags::TYPE_4;
    if matches!(requested, AntiAliasing::Off | AntiAliasing::Taa)
        || !gpu.framebuffer_sample_counts().contains(msaa)
    {
        return Ok(AntiAliasing::Off);
    }
    for (format, usage) in [
        (format, COLOR_USAGE),
        (HDR_FORMAT, COLOR_USAGE),
        (DEPTH_FORMAT, depth_usage(sampled_depth)),
    ] {
        let props = match gpu.image_format_properties(format, usage) {
            Ok(props) => props,
            Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED) => return Ok(AntiAliasing::Off),
            Err(error) => return Err(error).context("query Vulkan MSAA attachment support"),
        };
        if !props.sample_counts.contains(msaa)
            || extent.width > props.max_extent.width
            || extent.height > props.max_extent.height
        {
            return Ok(AntiAliasing::Off);
        }
    }
    Ok(requested)
}

fn depth_usage(sampled: bool) -> vk::ImageUsageFlags {
    if sampled {
        DEPTH_USAGE | vk::ImageUsageFlags::SAMPLED
    } else {
        DEPTH_USAGE
    }
}

pub(crate) struct RasterTargets {
    pub depth: Image,
    pub multisampled_color: Option<Image>,
}

impl RasterTargets {
    pub fn new(
        gpu: Rc<Gpu>,
        extent: vk::Extent2D,
        format: vk::Format,
        mode: AntiAliasing,
    ) -> Result<Self> {
        Self::with_depth_sampling(gpu, extent, format, mode, false)
    }

    pub fn with_depth_sampling(
        gpu: Rc<Gpu>,
        extent: vk::Extent2D,
        format: vk::Format,
        mode: AntiAliasing,
        sampled_depth: bool,
    ) -> Result<Self> {
        let depth = Image::new_with_samples(
            gpu.clone(),
            extent,
            DEPTH_FORMAT,
            depth_usage(sampled_depth),
            subresource(vk::ImageAspectFlags::DEPTH),
            samples(mode),
        )
        .context("create Vulkan camera depth attachment")?;
        let multisampled_color = color_image(gpu, extent, format, mode)?;
        Ok(Self {
            depth,
            multisampled_color,
        })
    }
}

pub(crate) fn color_image(
    gpu: Rc<Gpu>,
    extent: vk::Extent2D,
    format: vk::Format,
    mode: AntiAliasing,
) -> Result<Option<Image>> {
    if mode != AntiAliasing::Msaa4x {
        return Ok(None);
    }
    Image::new_with_samples(
        gpu,
        extent,
        format,
        COLOR_USAGE,
        subresource(vk::ImageAspectFlags::COLOR),
        samples(mode),
    )
    .map(Some)
    .context("create Vulkan multisampled color attachment")
}

pub(crate) fn color_attachment(
    resolved: vk::ImageView,
    multisampled: Option<&Image>,
    clear: [f32; 4],
) -> vk::RenderingAttachmentInfo<'static> {
    let layout = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
    let attachment = vk::RenderingAttachmentInfo::default()
        .image_layout(layout)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .clear_value(vk::ClearValue {
            color: vk::ClearColorValue { float32: clear },
        });
    match multisampled {
        Some(image) => attachment
            .image_view(image.view)
            .store_op(vk::AttachmentStoreOp::DONT_CARE)
            .resolve_mode(vk::ResolveModeFlags::AVERAGE)
            .resolve_image_view(resolved)
            .resolve_image_layout(layout),
        None => attachment
            .image_view(resolved)
            .store_op(vk::AttachmentStoreOp::STORE),
    }
}

pub(crate) fn depth_attachment(
    view: vk::ImageView,
    store: vk::AttachmentStoreOp,
) -> vk::RenderingAttachmentInfo<'static> {
    vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(store)
        .clear_value(vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 0.0,
                stencil: 0,
            },
        })
}

pub(crate) fn color_barrier(image: &Image) -> vk::ImageMemoryBarrier2<'static> {
    use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};

    // Discard the temporary color contents after ordering against the last draw and resolve.
    image_barrier(image.handle, vk::ImageAspectFlags::COLOR)
        .old_layout(vk::ImageLayout::UNDEFINED)
        .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .src_access_mask(Access::COLOR_ATTACHMENT_WRITE)
        .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .dst_access_mask(Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE)
}
