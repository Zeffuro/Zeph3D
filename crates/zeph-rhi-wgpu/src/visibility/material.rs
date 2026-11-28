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

pub(crate) const INDEXED_MATERIAL_BUFFERS: [wgpu::VertexBufferLayout<'static>; 2] = [
    wgpu::VertexBufferLayout {
        array_stride: size_of::<VisibilityMaterialVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x4, 2 => Float32x2, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4
        ],
    },
    wgpu::VertexBufferLayout {
        array_stride: size_of::<VisibilityInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![9 => Float32x4, 10 => Float32x4],
    },
];

pub(super) struct MaterialPipelines {
    pipelines: [Option<wgpu::RenderPipeline>; 4],
    pub(super) view: wgpu::BindGroup,
    target: (wgpu::TextureFormat, u32),
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    indirect: bool,
}

impl MaterialPipelines {
    pub(super) fn prepare(
        slot: &mut Option<Self>,
        device: &wgpu::Device,
        textures: &mut Textures,
        buffers: DrawBuffers<'_>,
        target: (wgpu::TextureFormat, u32),
        blend: Option<IndexedTransparency>,
        coverage: bool,
    ) -> Result<()> {
        if slot.as_ref().is_none_or(|current| current.target != target) {
            let texture = textures.layout().clone();
            let detail = textures.detail_layout(device)?;
            *slot = Some(gpu_errors(
                device,
                "creating indexed visibility material pipelines",
                || Self::new(device, &texture, detail, buffers, target, blend),
            )?);
        }
        let current = slot.as_mut().unwrap();
        if coverage && current.pipelines[3].is_none() {
            current.pipelines[3] = Some(gpu_errors(
                device,
                "creating indexed visibility coverage pipeline",
                || current.pipeline(device, None, "fs_indexed_coverage", true),
            )?);
        }
        Ok(())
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

    fn new(
        device: &wgpu::Device,
        texture: &wgpu::BindGroupLayout,
        detail: &wgpu::BindGroupLayout,
        buffers: DrawBuffers<'_>,
        target: (wgpu::TextureFormat, u32),
        blend: Option<IndexedTransparency>,
    ) -> Self {
        let (view, storage) = buffers;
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
            entries: &entries[..if storage.is_some() { 3 } else { 1 }],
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
        let mut current = Self {
            pipelines: Default::default(),
            view: match storage {
                Some([instances, visible]) => {
                    bind(device, &view_layout, [view, instances, visible])
                }
                None => bind(device, &view_layout, [view]),
            },
            target,
            layout,
            shader,
            indirect: storage.is_some(),
        };
        if let Some(mode) = blend {
            let fragment = match mode {
                IndexedTransparency::Sorted => "fs_indexed_blend",
                IndexedTransparency::Weighted => "fs_indexed_weighted",
            };
            current.pipelines[2] = Some(current.pipeline(device, blend, fragment, false));
        } else {
            current.pipelines[0] =
                Some(current.pipeline(device, None, "fs_indexed_material", false));
            current.pipelines[1] = Some(current.pipeline(device, None, "fs_indexed_mask", false));
        }
        current
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        blend: Option<IndexedTransparency>,
        fragment_entry: &str,
        coverage: bool,
    ) -> wgpu::RenderPipeline {
        let (format, samples) = self.target;
        let (vertex_entry, buffer_count) = if self.indirect {
            ("vs_indexed_material_indirect", 1)
        } else {
            ("vs_indexed_material_direct", 2)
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
                buffers: &INDEXED_MATERIAL_BUFFERS[..buffer_count],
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

    pub(super) fn bind_material(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        textures: &Textures,
        draw: Draw,
    ) {
        let variant = match draw.alpha.for_samples(self.target.1) {
            AlphaMode::Opaque => 0,
            AlphaMode::Mask => 1,
            AlphaMode::Blend => 2,
            AlphaMode::Coverage => 3,
        };
        pass.set_pipeline(self.pipelines[variant].as_ref().unwrap());
        bind_textures(pass, textures, draw);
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
