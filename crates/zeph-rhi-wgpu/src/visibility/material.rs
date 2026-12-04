use anyhow::Result;
use zeph_rhi::{
    AlphaMode, Draw, IndexedTransparency, MATERIAL_SHADER, VISIBILITY_MATERIAL_SHADER,
    VisibilityInstance, VisibilityMaterialVertex,
};

use crate::{
    attachments::DEPTH_FORMAT, gpu_errors, render::coverage_color_writes, texture::Textures,
    weighted,
};

use super::{DrawBuffers, bind};

const MATERIAL_VERTEX: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: size_of::<VisibilityMaterialVertex>() as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![
        0 => Float32x3, 1 => Float32x4, 2 => Float32x2, 3 => Float32x4,
        4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4
    ],
};
const MATERIAL_INSTANCE: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: size_of::<VisibilityInstance>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![9 => Float32x4, 10 => Float32x4],
};
pub(crate) const INDEXED_MATERIAL_BUFFERS: [wgpu::VertexBufferLayout<'static>; 2] =
    [MATERIAL_VERTEX, MATERIAL_INSTANCE];
pub(crate) const INDEXED_BASIS_BUFFERS: [wgpu::VertexBufferLayout<'static>; 3] = [
    MATERIAL_VERTEX,
    MATERIAL_INSTANCE,
    wgpu::VertexBufferLayout {
        array_stride: size_of::<[[f32; 4]; 3]>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![11 => Float32x4, 12 => Float32x4, 13 => Float32x4],
    },
];

pub(super) enum MaterialPass<'a> {
    Solid(&'a [Draw]),
    Blend(IndexedTransparency),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SolidVariants(u8);

impl SolidVariants {
    pub(super) fn from_draws(draws: &[Draw], samples: u32) -> Self {
        let mut variants = Self::default();
        for draw in draws.iter().filter(|draw| draw.alpha != AlphaMode::Blend) {
            variants.0 |= 1 << variant_index(draw.alpha.for_samples(samples));
        }
        variants
    }

    pub(super) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(super) fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    fn alphas(self) -> impl Iterator<Item = AlphaMode> {
        [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Coverage]
            .into_iter()
            .filter(move |&alpha| self.0 & (1 << variant_index(alpha)) != 0)
    }
}

pub(super) struct MaterialPipelines {
    pub(super) view: wgpu::BindGroup,
    program: MaterialProgram,
}

pub(super) struct MaterialProgram {
    pipelines: [Option<wgpu::RenderPipeline>; 4],
    target: (wgpu::TextureFormat, u32),
    view_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    indirect: bool,
    basis: bool,
}

impl MaterialPipelines {
    pub(super) fn prepare(
        slot: &mut Option<Self>,
        device: &wgpu::Device,
        textures: &mut Textures,
        buffers: DrawBuffers<'_>,
        target: (wgpu::TextureFormat, u32),
        pass: MaterialPass<'_>,
        basis: bool,
    ) -> Result<()> {
        let (view, storage) = buffers;
        if slot
            .as_ref()
            .is_none_or(|current| current.program.target != target)
        {
            let texture = textures.layout().clone();
            let detail = textures.detail_layout(device)?;
            *slot = Some(gpu_errors(
                device,
                "creating indexed visibility material bindings",
                || {
                    let program = MaterialProgram::new(
                        device,
                        &texture,
                        detail,
                        target,
                        storage.is_some(),
                        basis,
                    );
                    let view = match storage {
                        Some([instances, visible]) => {
                            bind(device, &program.view_layout, [view, instances, visible])
                        }
                        None => bind(device, &program.view_layout, [view]),
                    };
                    Self { view, program }
                },
            )?);
        }
        let program = &mut slot.as_mut().unwrap().program;
        match pass {
            MaterialPass::Solid(draws) => {
                for draw in draws.iter().filter(|draw| draw.alpha != AlphaMode::Blend) {
                    program.prepare_variant(device, draw.alpha.for_samples(target.1), None)?;
                }
            }
            MaterialPass::Blend(mode) => {
                program.prepare_variant(device, AlphaMode::Blend, Some(mode))?;
            }
        }
        Ok(())
    }

    pub(super) fn with_program(
        device: &wgpu::Device,
        view: &wgpu::Buffer,
        program: MaterialProgram,
    ) -> Result<Self> {
        let view = gpu_errors(device, "creating indexed visibility material view", || {
            bind(device, &program.view_layout, [view])
        })?;
        Ok(Self { view, program })
    }

    pub(super) fn matches_affine_target(&self, target: (wgpu::TextureFormat, u32)) -> bool {
        self.program.target == target && self.program.basis && !self.program.indirect
    }

    pub(super) fn prepare_textures(
        device: &wgpu::Device,
        textures: &mut Textures,
        draws: &[Draw],
        include_blend: bool,
    ) -> Result<()> {
        if !draws.is_empty() {
            textures.detail_layout(device)?;
        }
        for &draw in draws {
            if !include_blend && draw.alpha == AlphaMode::Blend {
                continue;
            }
            let (
                [base, metal, normal, occlusion, emissive],
                [base_sampler, metal_sampler, detail_samplers @ ..],
            ) = draw
                .lighting_material_bindings()
                .expect("validated indexed material draw");
            textures.prepare(device, base, base_sampler)?;
            textures.prepare(device, metal, metal_sampler)?;
            textures.prepare_detail(device, ([normal, occlusion, emissive], detail_samplers))?;
        }
        Ok(())
    }

    pub(super) fn bind_material(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        textures: &Textures,
        draw: Draw,
    ) {
        let variant = variant_index(draw.alpha.for_samples(self.program.target.1));
        pass.set_pipeline(self.program.pipelines[variant].as_ref().unwrap());
        bind_textures(pass, textures, draw);
    }
}

impl MaterialProgram {
    pub(super) fn prepare_affine(
        device: &wgpu::Device,
        texture: &wgpu::BindGroupLayout,
        detail: &wgpu::BindGroupLayout,
        target: (wgpu::TextureFormat, u32),
        variants: SolidVariants,
    ) -> Result<Self> {
        let mut program = gpu_errors(
            device,
            "creating indexed visibility material layouts",
            || Self::new(device, texture, detail, target, false, true),
        )?;
        program.prepare_solid(device, variants)?;
        Ok(program)
    }

    fn prepare_solid(&mut self, device: &wgpu::Device, variants: SolidVariants) -> Result<()> {
        for alpha in variants.alphas() {
            self.prepare_variant(device, alpha, None)?;
        }
        Ok(())
    }

    fn prepare_variant(
        &mut self,
        device: &wgpu::Device,
        alpha: AlphaMode,
        blend: Option<IndexedTransparency>,
    ) -> Result<()> {
        let variant = variant_index(alpha);
        if self.pipelines[variant].is_none() {
            self.pipelines[variant] = Some(gpu_errors(
                device,
                "creating indexed visibility material pipeline",
                || self.pipeline(device, alpha, blend),
            )?);
        }
        Ok(())
    }

    fn new(
        device: &wgpu::Device,
        texture: &wgpu::BindGroupLayout,
        detail: &wgpu::BindGroupLayout,
        target: (wgpu::TextureFormat, u32),
        indirect: bool,
        basis: bool,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Indexed visibility surface shader"),
            source: wgpu::ShaderSource::Wgsl(
                [
                    MATERIAL_SHADER,
                    VISIBILITY_MATERIAL_SHADER,
                    include_str!("../../shaders/visibility/material.wgsl"),
                ]
                .join("\n")
                .into(),
            ),
        });
        let storage_type = wgpu::BufferBindingType::Storage { read_only: true };
        let entries = [wgpu::BufferBindingType::Uniform, storage_type, storage_type];
        let entries = entries.map(|ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        });
        let entries: [_; 3] = std::array::from_fn(|binding| wgpu::BindGroupLayoutEntry {
            binding: binding as u32,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: entries[binding],
            count: None,
        });
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Indexed visibility material view layout"),
            entries: &entries[..if indirect { 3 } else { 1 }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Indexed visibility material pipeline layout"),
            bind_group_layouts: &[
                Some(texture),
                Some(texture),
                Some(detail),
                Some(&view_layout),
            ],
            immediate_size: 0,
        });
        Self {
            pipelines: Default::default(),
            target,
            view_layout,
            layout,
            shader,
            indirect,
            basis,
        }
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        alpha: AlphaMode,
        blend: Option<IndexedTransparency>,
    ) -> wgpu::RenderPipeline {
        let (format, samples) = self.target;
        let fragment_entry = match alpha {
            AlphaMode::Opaque => "fs_indexed_material",
            AlphaMode::Mask => "fs_indexed_mask",
            AlphaMode::Coverage => "fs_indexed_coverage",
            AlphaMode::Blend => match blend.expect("indexed transparency mode") {
                IndexedTransparency::Sorted => "fs_indexed_blend",
                IndexedTransparency::Weighted => "fs_indexed_weighted",
            },
        };
        let coverage = alpha == AlphaMode::Coverage;
        let (vertex_entry, buffers) = if self.indirect {
            (
                "vs_indexed_material_indirect",
                &INDEXED_MATERIAL_BUFFERS[..1],
            )
        } else if self.basis {
            ("vs_indexed_material_basis", &INDEXED_BASIS_BUFFERS[..])
        } else {
            ("vs_indexed_material_direct", &INDEXED_MATERIAL_BUFFERS[..])
        };
        let blended = blend.is_some();
        let direct_color = [Some(wgpu::ColorTargetState {
            format,
            blend: blended.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: coverage_color_writes(coverage),
        })];
        let targets = match blend {
            Some(IndexedTransparency::Weighted) => &weighted::COLOR_TARGETS[..],
            _ => &direct_color[..],
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Indexed visibility material pipeline"),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some(vertex_entry),
                compilation_options: Default::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(!blended),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                alpha_to_coverage_enabled: coverage,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some(fragment_entry),
                compilation_options: Default::default(),
                targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

fn variant_index(alpha: AlphaMode) -> usize {
    match alpha {
        AlphaMode::Opaque => 0,
        AlphaMode::Mask => 1,
        AlphaMode::Blend => 2,
        AlphaMode::Coverage => 3,
    }
}

pub(super) fn bind_textures(pass: &mut wgpu::RenderPass<'_>, textures: &Textures, draw: Draw) {
    let (
        [base, metal, normal, occlusion, emissive],
        [base_sampler, metal_sampler, detail_samplers @ ..],
    ) = draw
        .lighting_material_bindings()
        .expect("validated indexed material draw");
    let sampled = |handle, sampler| {
        textures
            .get_sampled(handle, sampler)
            .expect("prepared indexed material texture")
    };
    pass.set_bind_group(0, sampled(base, base_sampler), &[]);
    pass.set_bind_group(1, sampled(metal, metal_sampler), &[]);
    pass.set_bind_group(
        2,
        textures.detail(([normal, occlusion, emissive], detail_samplers)),
        &[],
    );
}
