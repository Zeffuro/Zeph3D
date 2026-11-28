use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ash::vk;
use bytemuck::Zeroable;
use zeph_rhi::{AlphaMode, AntiAliasing, Draw, LightingUniforms};

use crate::{
    ascii::AsciiOutput,
    buffer::HostBuffer,
    context::Gpu,
    pipeline::{Blend, Graphics, Pipeline, mesh_attributes, mesh_bindings},
    target::{fullscreen_attachment, needs_srgb_encoding},
};

#[derive(Default)]
pub(crate) struct RuntimeOverlays {
    pipelines: [Option<Pipeline>; 3],
}

fn kind(draw: Draw) -> usize {
    match (draw.raster_texture(), draw.alpha) {
        (None, _) => 0,
        (Some(_), AlphaMode::Blend) => 2,
        (Some(_), _) => 1,
    }
}

impl RuntimeOverlays {
    pub fn prepare(
        &mut self,
        gpu: &Rc<Gpu>,
        format: vk::Format,
        layouts: [vk::DescriptorSetLayout; 2],
        draws: impl Iterator<Item = Draw>,
    ) -> Result<()> {
        for draw in draws {
            let kind = kind(draw);
            let pipeline = &mut self.pipelines[kind];
            if pipeline.is_some() {
                continue;
            }
            let fragments = [c"fs_solid", c"fs_glyph", c"fs_image_blend"];
            let blends = [Blend::Replace, Blend::Replace, Blend::StraightSourceOver];
            ensure!(
                kind != 2 || gpu.supports_attachment_blend(format),
                "Vulkan destination format does not support UI image blending"
            );
            let bindings = mesh_bindings();
            let attributes = mesh_attributes();
            *pipeline = Some(
                Pipeline::new(
                    gpu.clone(),
                    &layouts[..1 + usize::from(kind != 0)],
                    Graphics {
                        shader: include_bytes!(concat!(env!("OUT_DIR"), "/hdr_overlay.spv")),
                        vertex: if kind == 2 { c"vs_blend" } else { c"vs_main" },
                        fragment: Some(fragments[kind]),
                        input: vk::PipelineVertexInputStateCreateInfo::default()
                            .vertex_binding_descriptions(&bindings[..1])
                            .vertex_attribute_descriptions(
                                &attributes[..if kind == 2 { 5 } else { 3 }],
                            ),
                        colors: &[format],
                        depth: false,
                        blend: blends[kind],
                        anti_aliasing: AntiAliasing::Off,
                    },
                )
                .context("create Vulkan runtime overlay pipeline")?,
            );
        }
        Ok(())
    }

    pub fn record(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        vertices: vk::Buffer,
        uniform: vk::DescriptorSet,
        draws: impl Iterator<Item = (Draw, Option<vk::DescriptorSet>)>,
    ) {
        let bind_point = vk::PipelineBindPoint::GRAPHICS;
        let mut active_pipeline = vk::Pipeline::null();
        unsafe {
            device.cmd_bind_vertex_buffers(cmd, 0, &[vertices], &[0]);
            for (draw, texture) in draws {
                let pipeline = self.pipelines[kind(draw)]
                    .as_ref()
                    .expect("runtime overlay pipeline was prepared");
                if active_pipeline != pipeline.handle {
                    device.cmd_bind_pipeline(cmd, bind_point, pipeline.handle);
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        bind_point,
                        pipeline.layout,
                        0,
                        &[uniform],
                        &[],
                    );
                    active_pipeline = pipeline.handle;
                }
                if let Some(texture) = texture {
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        bind_point,
                        pipeline.layout,
                        1,
                        &[texture],
                        &[],
                    );
                }
                device.cmd_draw(cmd, draw.vertex_count, 1, draw.first_vertex, 0);
            }
        }
    }
}

pub(crate) struct AsciiOverlay {
    pipelines: RuntimeOverlays,
    _uniform: HostBuffer,
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    descriptor: vk::DescriptorSet,
    pub format: vk::SurfaceFormatKHR,
    gpu: Rc<Gpu>,
}

impl AsciiOverlay {
    pub fn new(gpu: Rc<Gpu>, format: vk::SurfaceFormatKHR) -> Result<Self> {
        let uniform = HostBuffer::new(
            gpu.clone(),
            size_of::<LightingUniforms>(),
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let mut values = LightingUniforms::zeroed();
        values.settings[3] = if needs_srgb_encoding(format) {
            1.0
        } else {
            0.0
        };
        uniform.write(&[bytemuck::bytes_of(&values)])?;
        let mut result = Self {
            pipelines: RuntimeOverlays::default(),
            _uniform: uniform,
            layout: vk::DescriptorSetLayout::null(),
            pool: vk::DescriptorPool::null(),
            descriptor: vk::DescriptorSet::null(),
            format,
            gpu,
        };
        let device = &result.gpu.device;
        let descriptor_type = vk::DescriptorType::UNIFORM_BUFFER;
        let bindings = [vk::DescriptorSetLayoutBinding::default()
            .descriptor_type(descriptor_type)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let sizes = [vk::DescriptorPoolSize::default()
            .ty(descriptor_type)
            .descriptor_count(1)];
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
            result.descriptor = device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(result.pool)
                    .set_layouts(&[result.layout]),
            )?[0];
            let buffers = [vk::DescriptorBufferInfo::default()
                .buffer(result._uniform.handle())
                .range(size_of::<LightingUniforms>() as u64)];
            device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(result.descriptor)
                    .descriptor_type(descriptor_type)
                    .buffer_info(&buffers)],
                &[],
            );
        }
        Ok(result)
    }

    pub fn prepare(
        &mut self,
        texture_layout: vk::DescriptorSetLayout,
        draws: impl Iterator<Item = Draw>,
    ) -> Result<()> {
        self.pipelines.prepare(
            &self.gpu,
            self.format.format,
            [self.layout, texture_layout],
            draws,
        )
    }

    pub fn record(
        &self,
        output: AsciiOutput<'_>,
        cmd: vk::CommandBuffer,
        vertices: vk::Buffer,
        draws: impl Iterator<Item = (Draw, Option<vk::DescriptorSet>)>,
    ) {
        let device = &self.gpu.device;
        let area = vk::Rect2D::default().extent(output.extent);
        let viewport = vk::Viewport::default()
            .width(output.extent.width as f32)
            .height(output.extent.height as f32)
            .max_depth(1.0);
        let colors = [fullscreen_attachment(output.view).load_op(vk::AttachmentLoadOp::LOAD)];
        let rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&colors);
        unsafe {
            device.cmd_begin_rendering(cmd, &rendering);
            device.cmd_set_viewport(cmd, 0, &[viewport]);
            device.cmd_set_scissor(cmd, 0, &[area]);
        }
        self.pipelines
            .record(device, cmd, vertices, self.descriptor, draws);
        unsafe { device.cmd_end_rendering(cmd) };
    }
}

impl Drop for AsciiOverlay {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_descriptor_pool(self.pool, None);
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.layout, None);
        }
    }
}
