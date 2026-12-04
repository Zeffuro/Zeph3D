mod mesh_input;

use std::{cell::OnceCell, ffi::CStr, io::Cursor, rc::Rc};

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{AlphaMode, AntiAliasing, Draw, DrawTexture};

use crate::{
    context::{DEPTH_FORMAT, Gpu},
    multisample::{self, HDR_FORMAT},
    oit::OitConfig,
    texture::TextureBindings,
};

pub(crate) struct Graphics<'a> {
    pub shader: &'a [u8],
    pub vertex: &'a CStr,
    pub fragment: Option<&'a CStr>,
    pub input: vk::PipelineVertexInputStateCreateInfo<'a>,
    pub colors: &'a [vk::Format],
    pub depth: bool,
    pub blend: Blend,
    pub anti_aliasing: AntiAliasing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Blend {
    Replace,
    Coverage,
    SourceOver,
    StraightSourceOver,
    Additive,
}

impl Blend {
    pub fn from_alpha(alpha: AlphaMode) -> Self {
        match alpha {
            AlphaMode::Opaque | AlphaMode::Mask => Self::Replace,
            AlphaMode::Coverage => Self::Coverage,
            AlphaMode::Blend => Self::SourceOver,
        }
    }

    fn attachment(self) -> vk::PipelineColorBlendAttachmentState {
        let state = vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA);
        let dst = match self {
            Self::Replace => return state,
            Self::Coverage => {
                return state.color_write_mask(
                    vk::ColorComponentFlags::R
                        | vk::ColorComponentFlags::G
                        | vk::ColorComponentFlags::B,
                );
            }
            Self::SourceOver | Self::StraightSourceOver => vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
            Self::Additive => vk::BlendFactor::ONE,
        };
        let src = if self == Self::StraightSourceOver {
            vk::BlendFactor::SRC_ALPHA
        } else {
            vk::BlendFactor::ONE
        };
        state
            .blend_enable(true)
            .src_color_blend_factor(src)
            .dst_color_blend_factor(dst)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(dst)
            .alpha_blend_op(vk::BlendOp::ADD)
    }
}

pub(crate) struct Pipeline {
    pub handle: vk::Pipeline,
    pub layout: vk::PipelineLayout,
    gpu: Rc<Gpu>,
}

struct ShaderModule<'a> {
    device: &'a ash::Device,
    handle: vk::ShaderModule,
}

impl<'a> ShaderModule<'a> {
    fn new(device: &'a ash::Device, shader: &[u8]) -> Result<Self> {
        let code = ash::util::read_spv(&mut Cursor::new(shader))?;
        let handle = unsafe {
            device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
        }?;
        Ok(Self { device, handle })
    }
}

impl Drop for ShaderModule<'_> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_shader_module(self.handle, None) };
    }
}

impl Pipeline {
    pub fn compute(
        gpu: Rc<Gpu>,
        bindings: vk::DescriptorSetLayout,
        shader: &[u8],
        entry: &CStr,
    ) -> Result<Self> {
        let layouts = [bindings];
        let layout = vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts);
        let mut result = Self {
            handle: vk::Pipeline::null(),
            layout: unsafe { gpu.device.create_pipeline_layout(&layout, None) }?,
            gpu,
        };
        let device = &result.gpu.device;
        let code = ash::util::read_spv(&mut Cursor::new(shader))?;
        let module = unsafe {
            device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
        }?;
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(entry);
        let pipeline = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(result.layout);
        let created = unsafe {
            let created =
                device.create_compute_pipelines(vk::PipelineCache::null(), &[pipeline], None);
            device.destroy_shader_module(module, None);
            created
        };
        match created {
            Ok(pipelines) => result.handle = pipelines[0],
            Err((pipelines, error)) => {
                for pipeline in pipelines {
                    unsafe { device.destroy_pipeline(pipeline, None) };
                }
                return Err(error).context("create Vulkan compute pipeline");
            }
        }
        Ok(result)
    }

    pub fn new(
        gpu: Rc<Gpu>,
        layouts: &[vk::DescriptorSetLayout],
        graphics: Graphics<'_>,
    ) -> Result<Self> {
        Self::with_push_constants(gpu, layouts, graphics, &[])
    }

    pub fn without_depth_access(
        gpu: Rc<Gpu>,
        layouts: &[vk::DescriptorSetLayout],
        graphics: Graphics<'_>,
    ) -> Result<Self> {
        Self::create(gpu, layouts, graphics, None, &[], false)
    }

    pub fn with_push_constants(
        gpu: Rc<Gpu>,
        layouts: &[vk::DescriptorSetLayout],
        graphics: Graphics<'_>,
        ranges: &[vk::PushConstantRange],
    ) -> Result<Self> {
        Self::create(gpu, layouts, graphics, None, ranges, true)
    }

    pub fn with_fragment_shader(
        gpu: Rc<Gpu>,
        layouts: &[vk::DescriptorSetLayout],
        graphics: Graphics<'_>,
        fragment_shader: &[u8],
        ranges: &[vk::PushConstantRange],
    ) -> Result<Self> {
        Self::create(gpu, layouts, graphics, Some(fragment_shader), ranges, true)
    }

    fn create(
        gpu: Rc<Gpu>,
        layouts: &[vk::DescriptorSetLayout],
        graphics: Graphics<'_>,
        fragment_shader: Option<&[u8]>,
        ranges: &[vk::PushConstantRange],
        depth_access: bool,
    ) -> Result<Self> {
        let layout = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(layouts)
            .push_constant_ranges(ranges);
        let mut result = Self {
            handle: vk::Pipeline::null(),
            layout: unsafe { gpu.device.create_pipeline_layout(&layout, None) }?,
            gpu,
        };
        let device = &result.gpu.device;
        {
            let vertex = ShaderModule::new(device, graphics.shader)?;
            let fragment = fragment_shader
                .map(|shader| ShaderModule::new(device, shader))
                .transpose()?;
            let fragment_handle = fragment
                .as_ref()
                .map_or(vertex.handle, |shader| shader.handle);
            result.handle = Self::create_graphics_handle(
                device,
                result.layout,
                [vertex.handle, fragment_handle],
                &graphics,
                depth_access,
            )?;
        }
        Ok(result)
    }

    #[cfg(feature = "render-bench")]
    pub(crate) fn create_handle(
        device: &ash::Device,
        layout: vk::PipelineLayout,
        module: vk::ShaderModule,
        graphics: &Graphics<'_>,
        depth_access: bool,
    ) -> Result<vk::Pipeline> {
        Self::create_graphics_handle(device, layout, [module; 2], graphics, depth_access)
    }

    fn create_graphics_handle(
        device: &ash::Device,
        layout: vk::PipelineLayout,
        [vertex_module, fragment_module]: [vk::ShaderModule; 2],
        graphics: &Graphics<'_>,
        depth_access: bool,
    ) -> Result<vk::Pipeline> {
        let vertex_stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::VERTEX)
            .module(vertex_module)
            .name(graphics.vertex);
        let mut stages = [vertex_stage; 2];
        let stage_count = if let Some(fragment) = graphics.fragment {
            stages[1] = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fragment_module)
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
            .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
            .line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(multisample::samples(graphics.anti_aliasing))
            .alpha_to_coverage_enable(graphics.blend == Blend::Coverage);
        let depth_access = graphics.depth && depth_access;
        let depth = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(depth_access)
            .depth_write_enable(
                depth_access && matches!(graphics.blend, Blend::Replace | Blend::Coverage),
            )
            .depth_compare_op(vk::CompareOp::GREATER);
        let color_writes = [graphics.blend.attachment(); 2];
        let blend = vk::PipelineColorBlendStateCreateInfo::default()
            .attachments(&color_writes[..graphics.colors.len()]);
        let dynamic = vk::PipelineDynamicStateCreateInfo::default()
            .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(graphics.colors);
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
            .layout(layout)
            .push_next(&mut rendering);
        let created = unsafe {
            device.create_graphics_pipelines(vk::PipelineCache::null(), &[pipeline], None)
        };
        match created {
            Ok(pipelines) => Ok(pipelines[0]),
            Err((pipelines, err)) => {
                for pipeline in pipelines {
                    unsafe { device.destroy_pipeline(pipeline, None) };
                }
                Err(err).context("create Vulkan graphics pipeline")
            }
        }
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

pub(crate) use mesh_input::{MATERIAL_UV_BINDING, mesh_attributes, mesh_bindings};

pub(crate) struct BasicPipelines {
    pub color: Pipeline,
    terrain: OnceCell<Pipeline>,
    particle: OnceCell<Pipeline>,
    visibility: OnceCell<Pipeline>,
    visibility_material: MaterialPipelines,
    visibility_weighted: OnceCell<Pipeline>,
    visibility_basis_material: MaterialPipelines,
    visibility_basis_weighted: OnceCell<Pipeline>,
    texture: Pipeline,
    blended_sprite: OnceCell<Pipeline>,
    material: MaterialPipelines,
    detailed_material: MaterialPipelines,
    uv_material: MaterialPipelines,
    uv_detailed_material: MaterialPipelines,
    gpu: Rc<Gpu>,
    format: vk::Format,
    anti_aliasing: AntiAliasing,
}

#[derive(Default)]
struct MaterialPipelines {
    opaque: OnceCell<Pipeline>,
    mask: OnceCell<Pipeline>,
    coverage: OnceCell<Pipeline>,
    blend: OnceCell<Pipeline>,
}

impl MaterialPipelines {
    fn new(opaque: Pipeline) -> Self {
        Self {
            opaque: OnceCell::from(opaque),
            ..Self::default()
        }
    }

    fn variant(&self, alpha: AlphaMode) -> &OnceCell<Pipeline> {
        match alpha {
            AlphaMode::Opaque => &self.opaque,
            AlphaMode::Mask => &self.mask,
            AlphaMode::Coverage => &self.coverage,
            AlphaMode::Blend => &self.blend,
        }
    }
}

enum RasterShader {
    Color,
    Terrain,
    Particle,
    Sprite {
        blended: bool,
    },
    Material {
        alpha: AlphaMode,
        detailed: bool,
        separate_uvs: bool,
    },
}

impl BasicPipelines {
    pub fn anti_aliasing(&self) -> AntiAliasing {
        self.anti_aliasing
    }

    pub fn new(
        gpu: Rc<Gpu>,
        format: vk::Format,
        textures: &TextureBindings,
        anti_aliasing: AntiAliasing,
    ) -> Result<Self> {
        Ok(Self {
            color: Self::make_pipeline(
                gpu.clone(),
                format,
                &[],
                anti_aliasing,
                RasterShader::Color,
            )?,
            terrain: OnceCell::new(),
            particle: OnceCell::new(),
            visibility: OnceCell::new(),
            visibility_material: MaterialPipelines::default(),
            visibility_weighted: OnceCell::new(),
            visibility_basis_material: MaterialPipelines::default(),
            visibility_basis_weighted: OnceCell::new(),
            texture: Self::make_pipeline(
                gpu.clone(),
                format,
                &[textures.layout],
                anti_aliasing,
                RasterShader::Sprite { blended: false },
            )?,
            blended_sprite: OnceCell::new(),
            material: MaterialPipelines::new(Self::make_pipeline(
                gpu.clone(),
                format,
                &[textures.layout, textures.layout],
                anti_aliasing,
                RasterShader::Material {
                    alpha: AlphaMode::Opaque,
                    detailed: false,
                    separate_uvs: false,
                },
            )?),
            detailed_material: MaterialPipelines::new(Self::make_pipeline(
                gpu.clone(),
                format,
                &[textures.layout, textures.layout, textures.detail_layout],
                anti_aliasing,
                RasterShader::Material {
                    alpha: AlphaMode::Opaque,
                    detailed: true,
                    separate_uvs: false,
                },
            )?),
            uv_material: MaterialPipelines::default(),
            uv_detailed_material: MaterialPipelines::default(),
            gpu,
            format,
            anti_aliasing,
        })
    }

    pub fn prepare_draws(&self, draws: &[Draw], textures: &TextureBindings) -> Result<()> {
        let layouts = [textures.layout, textures.layout, textures.detail_layout];
        for draw in draws {
            let alpha = draw
                .alpha
                .for_samples(multisample::samples(self.anti_aliasing).as_raw());
            let separate_uvs = draw.has_separate_uvs();
            if alpha == AlphaMode::Opaque && !separate_uvs {
                continue;
            }
            let (cell, used_layouts, raster): (_, &[_], _) = if draw.is_particle() {
                (&self.particle, &[], RasterShader::Particle)
            } else if matches!(draw.raster_texture(), Some(DrawTexture::Sprite(_))) {
                (
                    &self.blended_sprite,
                    &layouts[..1],
                    RasterShader::Sprite { blended: true },
                )
            } else {
                let detailed = matches!(draw.texture, Some(DrawTexture::DetailedMaterial { .. }));
                let pipelines = self.material_variants(detailed, separate_uvs);
                let count = if detailed { 3 } else { 2 };
                (
                    pipelines.variant(alpha),
                    &layouts[..count],
                    RasterShader::Material {
                        alpha,
                        detailed,
                        separate_uvs,
                    },
                )
            };
            if cell.get().is_none() {
                ensure!(
                    alpha != AlphaMode::Blend || self.gpu.supports_attachment_blend(self.format),
                    "Vulkan attachment format {:?} does not support blending",
                    self.format
                );
                let pipeline = Self::make_pipeline(
                    self.gpu.clone(),
                    self.format,
                    used_layouts,
                    self.anti_aliasing,
                    raster,
                )?;
                assert!(cell.set(pipeline).is_ok());
            }
        }
        Ok(())
    }

    pub fn prepare_terrain(&self, layout: vk::DescriptorSetLayout) -> Result<()> {
        if self.terrain.get().is_none() {
            let pipeline = Self::make_pipeline(
                self.gpu.clone(),
                self.format,
                &[layout],
                self.anti_aliasing,
                RasterShader::Terrain,
            )
            .context("create Vulkan Standard terrain pipeline")?;
            assert!(self.terrain.set(pipeline).is_ok());
        }
        Ok(())
    }

    pub fn terrain(&self) -> &Pipeline {
        self.terrain.get().expect("terrain pipeline was prepared")
    }

    fn material_variants(&self, detailed: bool, separate_uvs: bool) -> &MaterialPipelines {
        match (detailed, separate_uvs) {
            (false, false) => &self.material,
            (true, false) => &self.detailed_material,
            (false, true) => &self.uv_material,
            (true, true) => &self.uv_detailed_material,
        }
    }

    pub fn material(&self, alpha: AlphaMode, detailed: bool, separate_uvs: bool) -> &Pipeline {
        self.material_variants(detailed, separate_uvs)
            .variant(alpha.for_samples(multisample::samples(self.anti_aliasing).as_raw()))
            .get()
            .expect("material pipeline was prepared")
    }

    pub fn particle(&self) -> &Pipeline {
        self.particle.get().expect("particle pipeline was prepared")
    }

    pub fn sprite(&self, alpha: AlphaMode) -> &Pipeline {
        if alpha == AlphaMode::Blend {
            self.blended_sprite
                .get()
                .expect("sprite pipeline was prepared")
        } else {
            &self.texture
        }
    }

    pub fn visibility(&self) -> Result<&Pipeline> {
        if self.visibility.get().is_none() {
            let pipeline =
                crate::visibility::pipeline(self.gpu.clone(), self.format, self.anti_aliasing)?;
            assert!(self.visibility.set(pipeline).is_ok());
        }
        Ok(self
            .visibility
            .get()
            .expect("visibility pipeline was prepared"))
    }

    pub fn visibility_material(
        &self,
        alpha: AlphaMode,
        textures: &TextureBindings,
        weighted: bool,
        basis: bool,
    ) -> Result<&Pipeline> {
        let alpha = alpha.for_samples(multisample::samples(self.anti_aliasing).as_raw());
        let cell = match (basis, weighted) {
            (false, true) => &self.visibility_weighted,
            (true, true) => &self.visibility_basis_weighted,
            (false, false) => self.visibility_material.variant(alpha),
            (true, false) => self.visibility_basis_material.variant(alpha),
        };
        if cell.get().is_none() {
            ensure!(
                weighted
                    || alpha != AlphaMode::Blend
                    || self.gpu.supports_attachment_blend(self.format),
                "Vulkan attachment format {:?} does not support indexed blending",
                self.format
            );
            let layouts = [textures.layout, textures.layout, textures.detail_layout];
            let pipeline = crate::visibility::material_pipeline(
                self.gpu.clone(),
                self.format,
                self.anti_aliasing,
                &layouts,
                alpha,
                weighted,
                basis,
            )?;
            assert!(cell.set(pipeline).is_ok());
        }
        Ok(cell
            .get()
            .expect("visibility material pipeline was prepared"))
    }

    pub fn oit_config(&self, extent: vk::Extent2D, hdr: bool) -> OitConfig {
        OitConfig {
            extent,
            format: if hdr { HDR_FORMAT } else { self.format },
            anti_aliasing: self.anti_aliasing,
        }
    }

    fn make_pipeline(
        gpu: Rc<Gpu>,
        color: vk::Format,
        layouts: &[vk::DescriptorSetLayout],
        anti_aliasing: AntiAliasing,
        raster: RasterShader,
    ) -> Result<Pipeline> {
        let bindings = mesh_bindings();
        let attributes = mesh_attributes();
        let color_attributes = [attributes[0], attributes[1], attributes[3], attributes[4]];
        let mask_attributes = [
            attributes[0],
            attributes[1],
            attributes[2],
            attributes[3],
            attributes[4],
            attributes[8],
        ];
        let uv_material_attributes = [
            attributes[0],
            attributes[1],
            attributes[2],
            attributes[3],
            attributes[4],
            attributes[9],
        ];
        let uv_mask_attributes = [
            attributes[0],
            attributes[1],
            attributes[2],
            attributes[3],
            attributes[4],
            attributes[8],
            attributes[9],
        ];
        let (shader, vertex, fragment, used_attributes): (&[u8], _, _, &[_]) = match raster {
            RasterShader::Color => (
                include_bytes!(concat!(env!("OUT_DIR"), "/vertex_color.spv")),
                c"vs_main",
                c"fs_main",
                &color_attributes,
            ),
            RasterShader::Terrain => (
                include_bytes!(concat!(env!("OUT_DIR"), "/standard_terrain.spv")),
                c"vs_material",
                c"fs_standard_terrain",
                &attributes[..5],
            ),
            RasterShader::Particle => (
                include_bytes!(concat!(env!("OUT_DIR"), "/particle.spv")),
                c"vs_main",
                c"fs_main",
                &attributes[..3],
            ),
            RasterShader::Sprite { blended } => (
                include_bytes!(concat!(env!("OUT_DIR"), "/texture.spv")),
                if blended { c"vs_blend" } else { c"vs_main" },
                if blended { c"fs_blend" } else { c"fs_main" },
                &attributes[..5],
            ),
            RasterShader::Material {
                alpha,
                detailed,
                separate_uvs,
            } => {
                let (vertex, fragment, inputs): (_, _, &[_]) = match (separate_uvs, detailed, alpha)
                {
                    (false, false, AlphaMode::Opaque) => {
                        (c"vs_material", c"fs_material", &attributes[..5])
                    }
                    (false, false, AlphaMode::Mask) => (c"vs_mask", c"fs_mask", &mask_attributes),
                    (false, false, AlphaMode::Coverage) => {
                        (c"vs_mask", c"fs_coverage", &mask_attributes)
                    }
                    (false, false, AlphaMode::Blend) => {
                        (c"vs_material", c"fs_blend", &attributes[..5])
                    }
                    (false, true, AlphaMode::Opaque) => {
                        (c"vs_detail", c"fs_detail", &attributes[..9])
                    }
                    (false, true, AlphaMode::Mask) => {
                        (c"vs_detail", c"fs_mask_detail", &attributes[..9])
                    }
                    (false, true, AlphaMode::Coverage) => {
                        (c"vs_detail", c"fs_coverage_detail", &attributes[..9])
                    }
                    (false, true, AlphaMode::Blend) => {
                        (c"vs_detail", c"fs_blend_detail", &attributes[..9])
                    }
                    (true, false, AlphaMode::Opaque) => (
                        c"vs_uv_material",
                        c"fs_uv_material",
                        &uv_material_attributes,
                    ),
                    (true, false, AlphaMode::Mask) => {
                        (c"vs_uv_mask", c"fs_uv_mask", &uv_mask_attributes)
                    }
                    (true, false, AlphaMode::Coverage) => {
                        (c"vs_uv_mask", c"fs_uv_coverage", &uv_mask_attributes)
                    }
                    (true, false, AlphaMode::Blend) => {
                        (c"vs_uv_material", c"fs_uv_blend", &uv_material_attributes)
                    }
                    (true, true, AlphaMode::Opaque) => {
                        (c"vs_uv_detail", c"fs_uv_detail", &attributes)
                    }
                    (true, true, AlphaMode::Mask) => {
                        (c"vs_uv_detail", c"fs_uv_mask_detail", &attributes)
                    }
                    (true, true, AlphaMode::Coverage) => {
                        (c"vs_uv_detail", c"fs_uv_coverage_detail", &attributes)
                    }
                    (true, true, AlphaMode::Blend) => {
                        (c"vs_uv_detail", c"fs_uv_blend_detail", &attributes)
                    }
                };
                (
                    include_bytes!(concat!(env!("OUT_DIR"), "/material.spv")),
                    vertex,
                    fragment,
                    inputs,
                )
            }
        };
        let uv_bindings = [bindings[0], bindings[2]];
        let used_bindings: &[_] = match raster {
            RasterShader::Material {
                alpha,
                detailed,
                separate_uvs,
            } => match (detailed || alpha.is_masked(), separate_uvs) {
                (false, false) => &bindings[..1],
                (true, false) => &bindings[..2],
                (false, true) => &uv_bindings,
                (true, true) => &bindings,
            },
            _ => &bindings[..1],
        };
        let input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(used_bindings)
            .vertex_attribute_descriptions(used_attributes);
        Pipeline::new(
            gpu,
            layouts,
            Graphics {
                shader,
                vertex,
                fragment: Some(fragment),
                input,
                colors: &[color],
                depth: true,
                blend: match raster {
                    RasterShader::Particle => Blend::SourceOver,
                    RasterShader::Sprite { blended: true } => Blend::StraightSourceOver,
                    RasterShader::Material { alpha, .. } => Blend::from_alpha(alpha),
                    _ => Blend::Replace,
                },
                anti_aliasing,
            },
        )
    }
}
