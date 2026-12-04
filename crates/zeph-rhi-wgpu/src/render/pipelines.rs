use zeph_rhi::{
    AlphaMode, MATERIAL_SHADER, MaterialDetailVertex, MaterialUvVertex, PARTICLE_SHADER, SHADER,
    TEXTURE_SET, TEXTURE_SHADER, Vertex,
};

use crate::attachments::DEPTH_FORMAT;

pub(crate) const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x2, 3 => Float32x4, 4 => Float32x4];
const DETAIL_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![5 => Float32x4, 6 => Float32x4, 7 => Float32, 8 => Float32];
const UV_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![9 => Float32x2, 10 => Float32x2, 11 => Float32x2, 12 => Float32x2];

pub(crate) const MATERIAL_VERTEX_BUFFERS: [wgpu::VertexBufferLayout<'static>; 3] = [
    vertex_layout(&VERTEX_ATTRIBUTES),
    wgpu::VertexBufferLayout {
        array_stride: size_of::<MaterialDetailVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &DETAIL_ATTRIBUTES,
    },
    wgpu::VertexBufferLayout {
        array_stride: size_of::<MaterialUvVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &UV_ATTRIBUTES,
    },
];

pub(crate) struct Pipelines {
    pub(super) colored: wgpu::RenderPipeline,
    pub(super) terrain: Option<wgpu::RenderPipeline>,
    pub(super) particle: Option<wgpu::RenderPipeline>,
    pub(crate) textured: wgpu::RenderPipeline,
    pub(super) blended_sprite: Option<wgpu::RenderPipeline>,
    sprite_layout: wgpu::PipelineLayout,
    materials: [[[Option<wgpu::RenderPipeline>; 4]; 2]; 2],
}

impl Pipelines {
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        Self::with_samples(device, format, texture_layout, Some(samples))
    }

    pub(crate) fn new_overlay(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
        samples: Option<u32>,
    ) -> Self {
        let mut pipelines = Self::with_samples(device, format, texture_layout, samples);
        pipelines.blended_sprite = Some(pipelines.create_blended_sprite(device, format, samples));
        pipelines
    }

    fn with_samples(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
        samples: Option<u32>,
    ) -> Self {
        let [position, color, _, normal, view] = VERTEX_ATTRIBUTES;
        let color_attributes = [position, color, normal, view];
        let mut bind_group_layouts = [None; TEXTURE_SET as usize + 1];
        bind_group_layouts[TEXTURE_SET as usize] = Some(texture_layout);
        let sprite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Showcase textured pipeline layout"),
            bind_group_layouts: &bind_group_layouts,
            immediate_size: 0,
        });
        Self {
            colored: create_pipeline(
                device,
                format,
                SHADER,
                ("vs_main", "fs_main"),
                None,
                &[vertex_layout(&color_attributes)],
                (samples, false, None),
            ),
            terrain: None,
            particle: None,
            textured: create_pipeline(
                device,
                format,
                TEXTURE_SHADER,
                ("vs_main", "fs_main"),
                Some(&sprite_layout),
                &[vertex_layout(&VERTEX_ATTRIBUTES)],
                (samples, false, None),
            ),
            blended_sprite: None,
            sprite_layout,
            materials: Default::default(),
        }
    }

    pub(super) fn create_blended_sprite(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: Option<u32>,
    ) -> wgpu::RenderPipeline {
        create_pipeline(
            device,
            format,
            TEXTURE_SHADER,
            ("vs_blend", "fs_blend"),
            Some(&self.sprite_layout),
            &[vertex_layout(&VERTEX_ATTRIBUTES)],
            (samples, false, Some(wgpu::BlendState::ALPHA_BLENDING)),
        )
    }

    pub(super) fn material(
        &self,
        detailed: bool,
        separate_uvs: bool,
        alpha: AlphaMode,
    ) -> &wgpu::RenderPipeline {
        self.materials[usize::from(separate_uvs)][usize::from(detailed)][alpha_index(alpha)]
            .as_ref()
            .expect("prepared wgpu material pipeline")
    }

    pub(super) fn material_slot(
        &mut self,
        detailed: bool,
        separate_uvs: bool,
        alpha: AlphaMode,
    ) -> &mut Option<wgpu::RenderPipeline> {
        &mut self.materials[usize::from(separate_uvs)][usize::from(detailed)][alpha_index(alpha)]
    }
}

fn alpha_index(alpha: AlphaMode) -> usize {
    match alpha {
        AlphaMode::Opaque => 0,
        AlphaMode::Mask => 1,
        AlphaMode::Blend => 2,
        AlphaMode::Coverage => 3,
    }
}

pub(super) fn create_particle_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    samples: u32,
) -> wgpu::RenderPipeline {
    create_pipeline(
        device,
        format,
        PARTICLE_SHADER,
        ("vs_main", "fs_main"),
        None,
        &[vertex_layout(&VERTEX_ATTRIBUTES[..3])],
        (
            Some(samples),
            false,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        ),
    )
}

pub(super) fn create_material_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    texture_layout: &wgpu::BindGroupLayout,
    detail_layout: Option<&wgpu::BindGroupLayout>,
    samples: u32,
    alpha: AlphaMode,
    separate_uvs: bool,
) -> wgpu::RenderPipeline {
    let bind_groups = [Some(texture_layout), Some(texture_layout), detail_layout];
    let detailed = detail_layout.is_some();
    let has_details = detailed || alpha.is_masked();
    let [base, full_detail, full_uvs] = MATERIAL_VERTEX_BUFFERS;
    let detail = wgpu::VertexBufferLayout {
        attributes: if detailed {
            &DETAIL_ATTRIBUTES
        } else {
            &DETAIL_ATTRIBUTES[3..]
        },
        ..full_detail
    };
    let uvs = wgpu::VertexBufferLayout {
        attributes: if detailed {
            &UV_ATTRIBUTES
        } else {
            &UV_ATTRIBUTES[..1]
        },
        ..full_uvs
    };
    let buffers = [base, if has_details { detail } else { uvs.clone() }, uvs];
    let entries = match (separate_uvs, detailed, alpha) {
        (false, false, AlphaMode::Opaque) => ("vs_material", "fs_material"),
        (false, false, AlphaMode::Mask) => ("vs_mask", "fs_mask"),
        (false, false, AlphaMode::Coverage) => ("vs_mask", "fs_coverage"),
        (false, false, AlphaMode::Blend) => ("vs_material", "fs_blend"),
        (false, true, AlphaMode::Opaque) => ("vs_detail", "fs_detail"),
        (false, true, AlphaMode::Mask) => ("vs_detail", "fs_mask_detail"),
        (false, true, AlphaMode::Coverage) => ("vs_detail", "fs_coverage_detail"),
        (false, true, AlphaMode::Blend) => ("vs_detail", "fs_blend_detail"),
        (true, false, AlphaMode::Opaque) => ("vs_uv_material", "fs_uv_material"),
        (true, false, AlphaMode::Mask) => ("vs_uv_mask", "fs_uv_mask"),
        (true, false, AlphaMode::Coverage) => ("vs_uv_mask", "fs_uv_coverage"),
        (true, false, AlphaMode::Blend) => ("vs_uv_material", "fs_uv_blend"),
        (true, true, AlphaMode::Opaque) => ("vs_uv_detail", "fs_uv_detail"),
        (true, true, AlphaMode::Mask) => ("vs_uv_detail", "fs_uv_mask_detail"),
        (true, true, AlphaMode::Coverage) => ("vs_uv_detail", "fs_uv_coverage_detail"),
        (true, true, AlphaMode::Blend) => ("vs_uv_detail", "fs_uv_blend_detail"),
    };
    let group_count = if detailed { 3 } else { 2 };
    let buffer_count = 1 + usize::from(has_details) + usize::from(separate_uvs);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Showcase material pipeline layout"),
        bind_group_layouts: &bind_groups[..group_count],
        immediate_size: 0,
    });
    create_pipeline(
        device,
        format,
        MATERIAL_SHADER,
        entries,
        Some(&layout),
        &buffers[..buffer_count],
        (
            Some(samples),
            alpha == AlphaMode::Coverage,
            (alpha == AlphaMode::Blend).then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        ),
    )
}

pub(crate) const fn vertex_layout(
    attributes: &[wgpu::VertexAttribute],
) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes,
    }
}

pub(super) fn create_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    source: &str,
    (vertex_entry, fragment_entry): (&str, &str),
    layout: Option<&wgpu::PipelineLayout>,
    buffers: &[wgpu::VertexBufferLayout<'_>],
    (samples, coverage, blend): (Option<u32>, bool, Option<wgpu::BlendState>),
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Showcase shader"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Showcase pipeline"),
        layout,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(vertex_entry),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: samples.map(|_| wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(blend.is_none()),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples.unwrap_or(1),
            alpha_to_coverage_enabled: coverage,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(fragment_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend,
                write_mask: coverage_color_writes(coverage),
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn coverage_color_writes(coverage: bool) -> wgpu::ColorWrites {
    // Coverage uses the shader alpha for sample selection and keeps the opaque attachment alpha.
    if coverage {
        wgpu::ColorWrites::COLOR
    } else {
        wgpu::ColorWrites::ALL
    }
}
