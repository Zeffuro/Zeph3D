use zeph_rhi::AlphaMode;

use super::DEPTH_FORMAT;
use crate::render::coverage_color_writes;

pub(super) fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    vertex: (&str, &[wgpu::VertexBufferLayout<'_>]),
    fragment: Option<(&str, wgpu::TextureFormat)>,
    depth: bool,
    samples: u32,
) -> wgpu::RenderPipeline {
    geometry_pipeline(
        device,
        shader,
        layouts,
        vertex,
        fragment.map(|(entry, format)| (entry, Some(format))),
        depth.then_some(AlphaMode::Opaque),
        samples,
    )
}

pub(super) fn geometry_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    (vertex_entry, buffers): (&str, &[wgpu::VertexBufferLayout<'_>]),
    fragment: Option<(&str, Option<wgpu::TextureFormat>)>,
    depth: Option<AlphaMode>,
    samples: u32,
) -> wgpu::RenderPipeline {
    let blended = depth == Some(AlphaMode::Blend);
    let depth_only = fragment.is_some_and(|(entry, _)| entry == "fs_hdr_opaque_depth");
    let target = fragment
        .and_then(|(_, format)| format)
        .map(|format| wgpu::ColorTargetState {
            format,
            blend: blended.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: if depth_only {
                wgpu::ColorWrites::empty()
            } else {
                coverage_color_writes(depth == Some(AlphaMode::Coverage))
            },
        });
    let targets = if target.is_some() {
        std::slice::from_ref(&target)
    } else {
        &[]
    };
    geometry_pipeline_targets(
        device,
        shader,
        layouts,
        (vertex_entry, buffers),
        fragment.map(|(entry, _)| (entry, targets)),
        depth,
        samples,
    )
}

pub(super) fn geometry_pipeline_targets(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    (vertex_entry, buffers): (&str, &[wgpu::VertexBufferLayout<'_>]),
    fragment: Option<(&str, &[Option<wgpu::ColorTargetState>])>,
    depth: Option<AlphaMode>,
    samples: u32,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(vertex_entry),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vertex_entry),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: depth.map(|_| wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(depth != Some(AlphaMode::Blend)),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            // Reverse Z. Leave room for the original strict comparison and first-drawn depth ties.
            bias: wgpu::DepthBiasState {
                constant: if fragment.is_some_and(|(entry, _)| entry == "fs_hdr_opaque_depth") {
                    -2
                } else {
                    0
                },
                ..Default::default()
            },
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            alpha_to_coverage_enabled: depth == Some(AlphaMode::Coverage),
            ..Default::default()
        },
        fragment: fragment.map(|(entry, targets)| wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}
