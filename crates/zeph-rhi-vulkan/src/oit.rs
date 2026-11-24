use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk::{self, AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
use zeph_rhi::{AntiAliasing, IndexedTransparency, Transition, WeightedResource};

use crate::{
    context::Gpu,
    image::Image,
    multisample,
    pipeline::{Blend, Graphics, Pipeline},
    presentation::subresource,
    target::transition_image,
    texture::TextureSet,
};

pub(crate) const ACCUMULATION_FORMATS: [vk::Format; 2] =
    [vk::Format::R16G16B16A16_SFLOAT, vk::Format::R16_SFLOAT];
const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw(),
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct OitConfig {
    pub extent: vk::Extent2D,
    pub format: vk::Format,
    pub anti_aliasing: AntiAliasing,
}

#[derive(Default)]
pub(crate) struct OitCache {
    support: Option<(OitConfig, bool)>,
    targets: Option<OitTargets>,
}

impl OitCache {
    pub fn mode(&mut self, gpu: &Gpu, config: OitConfig) -> Result<IndexedTransparency> {
        if self
            .targets
            .as_ref()
            .is_some_and(|target| target.config != config)
        {
            self.release_targets();
        }
        let supported = match self.support {
            Some((prior, supported)) if prior == config => supported,
            _ => {
                let supported = config.supported(gpu)?;
                self.support = Some((config, supported));
                supported
            }
        };
        Ok(if supported {
            IndexedTransparency::Weighted
        } else {
            IndexedTransparency::Sorted
        })
    }

    pub fn prepare(&mut self, gpu: &Rc<Gpu>, config: OitConfig) -> Result<()> {
        if self.targets.is_none() {
            self.targets = Some(OitTargets::new(gpu.clone(), config)?);
        }
        Ok(())
    }

    pub fn release_targets(&mut self) {
        self.targets = None;
    }

    pub fn targets(&self) -> &OitTargets {
        self.targets
            .as_ref()
            .expect("weighted transparency targets were prepared")
    }
}

impl OitConfig {
    fn supported(self, gpu: &Gpu) -> Result<bool> {
        if !ACCUMULATION_FORMATS
            .into_iter()
            .all(|format| gpu.supports_attachment_blend(format))
        {
            return Ok(false);
        }
        for format in [
            self.format,
            ACCUMULATION_FORMATS[0],
            ACCUMULATION_FORMATS[1],
        ] {
            let props = match gpu.image_format_properties(format, USAGE) {
                Ok(props) => props,
                Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED) => return Ok(false),
                Err(error) => {
                    return Err(error)
                        .context("query Vulkan weighted transparency attachment support");
                }
            };
            if !props
                .sample_counts
                .contains(multisample::samples(self.anti_aliasing))
                || self.extent.width > props.max_extent.width
                || self.extent.height > props.max_extent.height
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

struct ResolveLayout {
    gpu: Rc<Gpu>,
    handle: vk::DescriptorSetLayout,
}

impl ResolveLayout {
    fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let bindings = [0, 1, 2].map(|index| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(index)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)
        });
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        let handle = unsafe { gpu.device.create_descriptor_set_layout(&info, None) }
            .context("create Vulkan weighted transparency resolve layout")?;
        Ok(Self { gpu, handle })
    }
}

impl Drop for ResolveLayout {
    fn drop(&mut self) {
        unsafe {
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.handle, None)
        };
    }
}

pub(crate) struct OitTargets {
    resolve: Pipeline,
    sampled: TextureSet,
    _layout: ResolveLayout,
    opaque: Image,
    accum: Image,
    optical: Image,
    config: OitConfig,
}

impl OitTargets {
    fn new(gpu: Rc<Gpu>, config: OitConfig) -> Result<Self> {
        let image = |format| {
            Image::new_with_samples(
                gpu.clone(),
                config.extent,
                format,
                USAGE,
                subresource(vk::ImageAspectFlags::COLOR),
                multisample::samples(config.anti_aliasing),
            )
        };
        let opaque =
            image(config.format).context("create Vulkan weighted transparency opaque color")?;
        let accum = image(ACCUMULATION_FORMATS[0])
            .context("create Vulkan weighted transparency color accumulation")?;
        let optical = image(ACCUMULATION_FORMATS[1])
            .context("create Vulkan weighted transparency optical depth")?;
        let layout = ResolveLayout::new(gpu.clone())?;
        let sampled = TextureSet::new(gpu.clone(), layout.handle, 3)?;
        let images = [opaque.view, accum.view, optical.view].map(|view| {
            vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(Layout::SHADER_READ_ONLY_OPTIMAL)
        });
        let writes: [_; 3] = std::array::from_fn(|index| {
            vk::WriteDescriptorSet::default()
                .dst_set(sampled.handle)
                .dst_binding(index as u32)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&images[index..=index])
        });
        unsafe { gpu.device.update_descriptor_sets(&writes, &[]) };
        let shader: &[u8] = match config.anti_aliasing {
            AntiAliasing::Off | AntiAliasing::Fxaa | AntiAliasing::Taa => {
                include_bytes!(concat!(env!("OUT_DIR"), "/oit_resolve.spv"))
            }
            AntiAliasing::Msaa4x => {
                include_bytes!(concat!(env!("OUT_DIR"), "/oit_resolve_msaa.spv"))
            }
        };
        let resolve = Pipeline::new(
            gpu,
            &[layout.handle],
            Graphics {
                shader,
                vertex: c"vs_oit_resolve",
                fragment: Some(c"fs_oit_resolve"),
                input: vk::PipelineVertexInputStateCreateInfo::default(),
                colors: &[config.format],
                depth: false,
                blend: Blend::Replace,
                anti_aliasing: AntiAliasing::Off,
            },
        )
        .context("create Vulkan weighted transparency resolve pipeline")?;
        Ok(Self {
            resolve,
            sampled,
            _layout: layout,
            opaque,
            accum,
            optical,
            config,
        })
    }

    pub fn opaque_attachment(&self, clear: [f32; 4]) -> vk::RenderingAttachmentInfo<'static> {
        multisample::color_attachment(self.opaque.view, None, clear)
    }

    pub fn transition(
        &self,
        resource: WeightedResource,
        transition: &Transition,
    ) -> vk::ImageMemoryBarrier2<'static> {
        let image = match resource {
            WeightedResource::Opaque => &self.opaque,
            WeightedResource::Accumulation => &self.accum,
            WeightedResource::OpticalDepth => &self.optical,
        };
        if transition.before.is_none() {
            // Order discard against the preceding frame's shader resolve.
            multisample::color_barrier(image)
                .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT | Stage::FRAGMENT_SHADER)
                .src_access_mask(Access::COLOR_ATTACHMENT_WRITE | Access::SHADER_SAMPLED_READ)
        } else {
            transition_image(image.handle, vk::ImageAspectFlags::COLOR, transition, false)
        }
    }

    pub fn accumulate(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        depth: &Image,
        record_blend: impl FnOnce(),
    ) {
        let depth = vk::RenderingAttachmentInfo::default()
            .image_view(depth.view)
            .image_layout(Layout::DEPTH_STENCIL_READ_ONLY_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::NONE);
        let accumulation = [&self.accum, &self.optical]
            .map(|image| multisample::color_attachment(image.view, None, [0.0; 4]));
        let extent = self.config.extent;
        let area = vk::Rect2D::default().extent(extent);
        let viewport = vk::Viewport::default()
            .width(extent.width as f32)
            .height(extent.height as f32)
            .max_depth(1.0);
        let info = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&accumulation)
            .depth_attachment(&depth);
        unsafe {
            device.cmd_begin_rendering(cmd, &info);
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_set_scissor(cmd, 0, &[area]);
        }
        record_blend();
        unsafe { device.cmd_end_rendering(cmd) };
    }

    pub fn resolve(&self, device: &ash::Device, cmd: vk::CommandBuffer, output: vk::ImageView) {
        let size = self.config.extent;
        let area = vk::Rect2D::default().extent(size);
        let viewport = vk::Viewport::default()
            .width(size.width as f32)
            .height(size.height as f32)
            .max_depth(1.0);
        let output = [vk::RenderingAttachmentInfo::default()
            .image_view(output)
            .image_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::DONT_CARE)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let info = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&output);
        unsafe {
            device.cmd_begin_rendering(cmd, &info);
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_set_scissor(cmd, 0, &[area]);
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.resolve.handle);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.resolve.layout,
                0,
                &[self.sampled.handle],
                &[],
            );
            device.cmd_draw(cmd, 3, 1, 0, 0);
            device.cmd_end_rendering(cmd);
        }
    }
}
