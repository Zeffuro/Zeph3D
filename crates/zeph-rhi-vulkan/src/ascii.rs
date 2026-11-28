use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{AntiAliasing, Extent, ascii};

use crate::{
    buffer::HostBuffer,
    context::Gpu,
    image::Image,
    pipeline::{Blend, Graphics, Pipeline},
    presentation::subresource,
    target::{fullscreen_attachment, is_srgb},
};

pub(crate) const CELL_FORMAT: vk::SurfaceFormatKHR = vk::SurfaceFormatKHR {
    format: vk::Format::R8G8B8A8_SRGB,
    color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR,
};

pub(crate) fn cell_extent(extent: vk::Extent2D, source: ascii::Source) -> vk::Extent2D {
    let cells = source.grid(Extent {
        width: extent.width,
        height: extent.height,
    });
    vk::Extent2D {
        width: cells.width,
        height: cells.height,
    }
}

pub(crate) struct AsciiPass {
    pipeline: Pipeline,
    binding: GlyphBinding,
    pub cells: Image,
    pub source: ascii::Source,
}

#[derive(Clone, Copy)]
pub(crate) struct AsciiOutput<'a> {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub extent: vk::Extent2D,
    pub format: vk::SurfaceFormatKHR,
    pub pass: &'a AsciiPass,
}

impl AsciiPass {
    pub fn new(
        gpu: Rc<Gpu>,
        extent: vk::Extent2D,
        output: vk::Format,
        source: ascii::Source,
        depth: Option<(vk::ImageView, AntiAliasing)>,
    ) -> Result<Self> {
        let cells = Image::new(
            gpu.clone(),
            extent,
            CELL_FORMAT.format,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
            subresource(vk::ImageAspectFlags::COLOR),
        )
        .context("create Vulkan ASCII cell color")?;
        let depth = depth.map(|(view, aa)| (view, aa == AntiAliasing::Msaa4x));
        let binding = GlyphBinding::new(gpu.clone(), cells.view, source, depth)?;
        let fragment = match (source, depth.is_some_and(|(_, msaa)| msaa), is_srgb(output)) {
            (ascii::Source::Color, _, true) => c"fs_glyphs_srgb",
            (ascii::Source::Color, _, false) => c"fs_glyphs_unorm",
            (ascii::Source::Contour, _, true) => c"fs_contour_srgb",
            (ascii::Source::Contour, _, false) => c"fs_contour_unorm",
            (ascii::Source::Depth, false, true) => c"fs_depth_srgb",
            (ascii::Source::Depth, false, false) => c"fs_depth_unorm",
            (ascii::Source::Depth, true, true) => c"fs_depth_msaa_srgb",
            (ascii::Source::Depth, true, false) => c"fs_depth_msaa_unorm",
        };
        let pipeline = Pipeline::new(
            gpu,
            &[binding.layout],
            Graphics {
                shader: include_bytes!(concat!(env!("OUT_DIR"), "/ascii.spv")),
                vertex: c"vs_glyphs",
                fragment: Some(fragment),
                input: vk::PipelineVertexInputStateCreateInfo::default(),
                colors: &[output],
                depth: false,
                blend: Blend::Replace,
                anti_aliasing: AntiAliasing::Off,
            },
        )
        .context("create Vulkan ASCII glyph pipeline")?;
        Ok(Self {
            pipeline,
            binding,
            cells,
            source,
        })
    }

    fn record(&self, device: &ash::Device, cmd: vk::CommandBuffer, output: AsciiOutput<'_>) {
        let area = vk::Rect2D::default().extent(output.extent);
        let viewport = vk::Viewport::default()
            .width(output.extent.width as f32)
            .height(output.extent.height as f32)
            .max_depth(1.0);
        let attachments = [fullscreen_attachment(output.view)];
        let info = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&attachments);
        unsafe {
            device.cmd_begin_rendering(cmd, &info);
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_set_scissor(cmd, 0, &[area]);
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline.handle);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline.layout,
                0,
                &[self.binding.set],
                &[],
            );
            device.cmd_draw(cmd, 3, 1, 0, 0);
            device.cmd_end_rendering(cmd);
        }
    }
}

impl AsciiOutput<'_> {
    pub fn record(self, device: &ash::Device, cmd: vk::CommandBuffer) {
        self.pass.record(device, cmd, self);
    }
}

struct GlyphBinding {
    gpu: Rc<Gpu>,
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    glyphs: HostBuffer,
}

impl GlyphBinding {
    fn new(
        gpu: Rc<Gpu>,
        cells: vk::ImageView,
        source: ascii::Source,
        depth: Option<(vk::ImageView, bool)>,
    ) -> Result<Self> {
        use vk::DescriptorType as Type;
        let rows = source.glyph_uniform();
        let glyphs = HostBuffer::new(
            gpu.clone(),
            size_of_val(&rows),
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        glyphs.write(&[bytemuck::cast_slice(&rows)])?;
        let mut result = Self {
            gpu,
            layout: vk::DescriptorSetLayout::null(),
            pool: vk::DescriptorPool::null(),
            set: vk::DescriptorSet::null(),
            glyphs,
        };
        let binding = |index, kind| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(index)
                .descriptor_type(kind)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)
        };
        let mut bindings = vec![
            binding(0, Type::SAMPLED_IMAGE),
            binding(1, Type::UNIFORM_BUFFER),
        ];
        let depth = depth.map(|(view, msaa)| (view, if msaa { 3 } else { 2 }));
        if let Some((_, index)) = depth {
            bindings.push(binding(index, Type::SAMPLED_IMAGE));
        }
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(Type::SAMPLED_IMAGE)
                .descriptor_count(1 + u32::from(depth.is_some())),
            vk::DescriptorPoolSize::default()
                .ty(Type::UNIFORM_BUFFER)
                .descriptor_count(1),
        ];
        let device = &result.gpu.device;
        unsafe {
            result.layout = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            result.pool = device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&sizes),
                None,
            )?;
            result.set = device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(result.pool)
                    .set_layouts(&[result.layout]),
            )?[0];
            let image = [vk::DescriptorImageInfo::default()
                .image_view(cells)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let uniform = [vk::DescriptorBufferInfo::default()
                .buffer(result.glyphs.handle())
                .range(size_of_val(&rows) as u64)];
            let mut writes = vec![
                vk::WriteDescriptorSet::default()
                    .dst_set(result.set)
                    .dst_binding(0)
                    .descriptor_type(Type::SAMPLED_IMAGE)
                    .image_info(&image),
                vk::WriteDescriptorSet::default()
                    .dst_set(result.set)
                    .dst_binding(1)
                    .descriptor_type(Type::UNIFORM_BUFFER)
                    .buffer_info(&uniform),
            ];
            let depth_image = depth.map(|(view, _)| {
                [vk::DescriptorImageInfo::default()
                    .image_view(view)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
            });
            if let Some(((_, index), image)) = depth.zip(depth_image.as_ref()) {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(result.set)
                        .dst_binding(index)
                        .descriptor_type(Type::SAMPLED_IMAGE)
                        .image_info(image),
                );
            }
            device.update_descriptor_sets(&writes, &[]);
        }
        Ok(result)
    }
}

impl Drop for GlyphBinding {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_descriptor_pool(self.pool, None);
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.layout, None);
        }
    }
}
