use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk::{self, AccessFlags2 as Access, PipelineStageFlags2 as Stage};
use zeph_rhi::{AntiAliasing, TextureFilter, TextureMipFilter, TextureSampler, Transition};

use crate::{
    context::Gpu,
    image::Image,
    multisample,
    pipeline::{Blend, Graphics, Pipeline},
    presentation::subresource,
    target::{DrawTarget, fullscreen_attachment, needs_srgb_encoding, transition_image},
    texture::{TextureBindings, TextureSet},
};

const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw(),
);

pub(crate) fn supported(gpu: &Gpu, format: vk::Format, extent: vk::Extent2D) -> Result<bool> {
    let features = vk::FormatFeatureFlags::COLOR_ATTACHMENT
        | vk::FormatFeatureFlags::SAMPLED_IMAGE
        | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
    if !gpu.optimal_format_features(format).contains(features) {
        return Ok(false);
    }
    let properties = match gpu.image_format_properties(format, USAGE) {
        Ok(properties) => properties,
        Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED) => return Ok(false),
        Err(error) => return Err(error).context("query Vulkan FXAA attachment support"),
    };
    Ok(properties
        .sample_counts
        .contains(vk::SampleCountFlags::TYPE_1)
        && (1..=properties.max_extent.width).contains(&extent.width)
        && (1..=properties.max_extent.height).contains(&extent.height))
}

pub(crate) struct Fxaa {
    linear: Pipeline,
    encoded: Option<Pipeline>,
    sampled: TextureSet,
    pub image: Image,
    extent: vk::Extent2D,
    format: vk::SurfaceFormatKHR,
}

impl Fxaa {
    pub fn new(
        gpu: &Rc<Gpu>,
        target: DrawTarget<'_>,
        bindings: &mut TextureBindings,
    ) -> Result<Self> {
        let image = Image::new(
            gpu.clone(),
            target.extent,
            target.format.format,
            USAGE,
            subresource(vk::ImageAspectFlags::COLOR),
        )
        .context("create Vulkan FXAA color input")?;
        let sampler = bindings.sampler(TextureSampler {
            mag_filter: TextureFilter::Linear,
            min_filter: TextureFilter::Linear,
            mip_filter: TextureMipFilter::None,
            ..TextureSampler::default()
        })?;
        let sampled = TextureSet::single(gpu.clone(), bindings.layout, image.view, sampler)?;
        let pipeline = |fragment| {
            Pipeline::new(
                gpu.clone(),
                &[bindings.layout],
                Graphics {
                    shader: include_bytes!(concat!(env!("OUT_DIR"), "/fxaa.spv")),
                    vertex: c"vs_fxaa",
                    fragment: Some(fragment),
                    input: vk::PipelineVertexInputStateCreateInfo::default(),
                    colors: &[target.format.format],
                    depth: false,
                    blend: Blend::Replace,
                    anti_aliasing: AntiAliasing::Off,
                },
            )
            .context("create Vulkan FXAA pipeline")
        };
        Ok(Self {
            linear: pipeline(c"fs_fxaa")?,
            encoded: needs_srgb_encoding(target.format)
                .then(|| pipeline(c"fs_fxaa_encoded"))
                .transpose()?,
            sampled,
            image,
            extent: target.extent,
            format: target.format,
        })
    }

    pub fn matches(&self, target: DrawTarget<'_>) -> bool {
        self.extent == target.extent && self.format == target.format
    }

    pub fn transition(&self, transition: &Transition) -> vk::ImageMemoryBarrier2<'static> {
        if transition.before.is_none() {
            return multisample::color_barrier(&self.image)
                .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT | Stage::FRAGMENT_SHADER)
                .src_access_mask(Access::COLOR_ATTACHMENT_WRITE | Access::SHADER_SAMPLED_READ);
        }
        transition_image(
            self.image.handle,
            vk::ImageAspectFlags::COLOR,
            transition,
            false,
        )
    }

    pub fn record(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        output: vk::ImageView,
        hdr: bool,
        record_overlays: impl FnOnce(),
    ) {
        let area = vk::Rect2D::default().extent(self.extent);
        let viewport = vk::Viewport::default()
            .width(self.extent.width as f32)
            .height(self.extent.height as f32)
            .max_depth(1.0);
        let attachments = [fullscreen_attachment(output)];
        let info = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&attachments);
        let pipeline = if hdr {
            self.encoded.as_ref().unwrap_or(&self.linear)
        } else {
            &self.linear
        };
        unsafe {
            device.cmd_begin_rendering(cmd, &info);
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_set_scissor(cmd, 0, &[area]);
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                pipeline.layout,
                0,
                &[self.sampled.handle],
                &[],
            );
            device.cmd_draw(cmd, 3, 1, 0, 0);
        }
        record_overlays();
        unsafe { device.cmd_end_rendering(cmd) };
    }
}
