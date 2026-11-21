use std::{ffi::CStr, io::Cursor, rc::Rc};

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{AntiAliasing, Vertex};

use crate::{
    context::{DEPTH_FORMAT, Gpu},
    multisample,
};

pub(crate) struct Graphics<'a> {
    pub shader: &'a [u8],
    pub vertex: &'a CStr,
    pub fragment: Option<&'a CStr>,
    pub input: vk::PipelineVertexInputStateCreateInfo<'a>,
    pub color: Option<vk::Format>,
    pub depth: bool,
    pub anti_aliasing: AntiAliasing,
}

pub(crate) struct Pipeline {
    pub handle: vk::Pipeline,
    pub layout: vk::PipelineLayout,
    gpu: Rc<Gpu>,
}

impl Pipeline {
    pub fn new(
        gpu: Rc<Gpu>,
        layouts: &[vk::DescriptorSetLayout],
        graphics: Graphics<'_>,
    ) -> Result<Self> {
        let layout = vk::PipelineLayoutCreateInfo::default().set_layouts(layouts);
        let mut result = Self {
            handle: vk::Pipeline::null(),
            layout: unsafe { gpu.device.create_pipeline_layout(&layout, None) }?,
            gpu,
        };
        let device = &result.gpu.device;
        let code = ash::util::read_spv(&mut Cursor::new(graphics.shader))?;
        let module = unsafe {
            device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
        }?;
        let vertex_stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::VERTEX)
            .module(module)
            .name(graphics.vertex);
        let mut stages = [vertex_stage; 2];
        let stage_count = if let Some(fragment) = graphics.fragment {
            stages[1] = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(module)
                .name(fragment);
            2
        } else {
            1
        };
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(multisample::samples(graphics.anti_aliasing));
        let depth = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(graphics.depth)
            .depth_write_enable(graphics.depth)
            .depth_compare_op(vk::CompareOp::GREATER);
        let color_writes = graphics.color.map(|_| {
            vk::PipelineColorBlendAttachmentState::default()
                .color_write_mask(vk::ColorComponentFlags::RGBA)
        });
        let blend =
            vk::PipelineColorBlendStateCreateInfo::default().attachments(color_writes.as_slice());
        let dynamic = vk::PipelineDynamicStateCreateInfo::default()
            .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(graphics.color.as_slice());
        if graphics.depth {
            rendering = rendering.depth_attachment_format(DEPTH_FORMAT);
        }
        let pipeline = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages[..stage_count])
            .vertex_input_state(&graphics.input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(result.layout)
            .push_next(&mut rendering);
        let created = unsafe {
            device.create_graphics_pipelines(vk::PipelineCache::null(), &[pipeline], None)
        };
        unsafe { device.destroy_shader_module(module, None) };
        match created {
            Ok(pipelines) => result.handle = pipelines[0],
            Err((pipelines, err)) => {
                for pipeline in pipelines {
                    unsafe { device.destroy_pipeline(pipeline, None) };
                }
                return Err(err).context("create Vulkan graphics pipeline");
            }
        }
        Ok(result)
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        unsafe {
            self.gpu.device.destroy_pipeline(self.handle, None);
            self.gpu.device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

pub(crate) struct BasicPipelines {
    pub color: Pipeline,
    pub texture: Pipeline,
}

impl BasicPipelines {
    pub fn new(
        gpu: Rc<Gpu>,
        format: vk::Format,
        texture_layout: vk::DescriptorSetLayout,
        anti_aliasing: AntiAliasing,
    ) -> Result<Self> {
        Ok(Self {
            color: Self::make_pipeline(gpu.clone(), format, None, anti_aliasing)?,
            texture: Self::make_pipeline(gpu, format, Some(texture_layout), anti_aliasing)?,
        })
    }

    fn make_pipeline(
        gpu: Rc<Gpu>,
        color: vk::Format,
        texture_layout: Option<vk::DescriptorSetLayout>,
        anti_aliasing: AntiAliasing,
    ) -> Result<Pipeline> {
        let shader: &[u8] = if texture_layout.is_some() {
            include_bytes!(concat!(env!("OUT_DIR"), "/texture.spv"))
        } else {
            include_bytes!(concat!(env!("OUT_DIR"), "/vertex_color.spv"))
        };
        let bindings = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(size_of::<Vertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attributes = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(std::mem::offset_of!(Vertex, clip_position) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(std::mem::offset_of!(Vertex, color) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(2)
                .binding(0)
                .format(vk::Format::R32G32_SFLOAT)
                .offset(std::mem::offset_of!(Vertex, uv) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(3)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(std::mem::offset_of!(Vertex, normal_roughness) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(4)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(std::mem::offset_of!(Vertex, view_metallic) as u32),
        ];
        let color_attributes = [attributes[0], attributes[1], attributes[3], attributes[4]];
        let used_attributes = if texture_layout.is_some() {
            &attributes[..3]
        } else {
            &color_attributes
        };
        let input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(used_attributes);
        Pipeline::new(
            gpu,
            texture_layout.as_slice(),
            Graphics {
                shader,
                vertex: c"vs_main",
                fragment: Some(c"fs_main"),
                input,
                color: Some(color),
                depth: true,
                anti_aliasing,
            },
        )
    }
}
