mod runtime;

use std::rc::Rc;

use anyhow::Result;
use ash::vk;
use zeph_rhi::{AntiAliasing, MAX_SCREEN_OVERLAY_VERTICES, ScreenVertex};

use crate::{
    buffer::HostBuffer,
    commands::image_barrier,
    context::Gpu,
    pipeline::{Blend, Graphics, Pipeline},
    target::fullscreen_attachment,
};

pub(crate) use runtime::{AsciiOverlay, RuntimeOverlays};

pub(crate) struct Overlay {
    pub format: vk::Format,
    pipeline: Pipeline,
    vertices: HostBuffer,
    count: u32,
}

impl Overlay {
    pub fn new(gpu: Rc<Gpu>, format: vk::Format) -> Result<Self> {
        let binding = [
            vk::VertexInputBindingDescription::default().stride(size_of::<ScreenVertex>() as u32)
        ];
        let attributes = [
            vk::VertexInputAttributeDescription::default().format(vk::Format::R32G32_SFLOAT),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(std::mem::offset_of!(ScreenVertex, color) as u32),
        ];
        let input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&binding)
            .vertex_attribute_descriptions(&attributes);
        let pipeline = Pipeline::new(
            gpu.clone(),
            &[],
            Graphics {
                shader: include_bytes!(concat!(env!("OUT_DIR"), "/screen_overlay.spv")),
                vertex: c"vs_main",
                fragment: Some(c"fs_main"),
                input,
                colors: &[format],
                depth: false,
                blend: Blend::Replace,
                anti_aliasing: AntiAliasing::Off,
            },
        )?;
        let vertices = HostBuffer::new(
            gpu,
            MAX_SCREEN_OVERLAY_VERTICES * size_of::<ScreenVertex>(),
            vk::BufferUsageFlags::VERTEX_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        Ok(Self {
            format,
            pipeline,
            vertices,
            count: 0,
        })
    }

    pub fn write(&mut self, vertices: &[ScreenVertex]) -> Result<()> {
        if !vertices.is_empty() {
            self.vertices.write(&[bytemuck::cast_slice(vertices)])?;
        }
        self.count = vertices.len() as u32;
        Ok(())
    }

    pub fn visible(&self) -> bool {
        self.count != 0
    }

    pub fn record(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        image: vk::Image,
        view: vk::ImageView,
        extent: vk::Extent2D,
    ) {
        use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
        let barrier = image_barrier(image, vk::ImageAspectFlags::COLOR)
            .old_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
            .new_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
            .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
            .src_access_mask(Access::COLOR_ATTACHMENT_WRITE)
            .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
            .dst_access_mask(Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE);
        let area = vk::Rect2D::default().extent(extent);
        let viewport = vk::Viewport::default()
            .width(extent.width as f32)
            .height(extent.height as f32)
            .max_depth(1.0);
        let colors = [fullscreen_attachment(view).load_op(vk::AttachmentLoadOp::LOAD)];
        let rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&colors);
        unsafe {
            device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[barrier]),
            );
            device.cmd_begin_rendering(cmd, &rendering);
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline.handle);
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_set_scissor(cmd, 0, &[area]);
            device.cmd_bind_vertex_buffers(cmd, 0, &[self.vertices.handle()], &[0]);
            device.cmd_draw(cmd, self.count, 1, 0, 0);
            device.cmd_end_rendering(cmd);
        }
    }
}
