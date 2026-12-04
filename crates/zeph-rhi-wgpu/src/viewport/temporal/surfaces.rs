use std::collections::{HashMap, hash_map::Entry};

use anyhow::Result;
use zeph_rhi::{AlphaMode, Draw, DrawTexture, Frame};

use crate::{
    attachments::{self, DEPTH_FORMAT},
    gpu_errors,
    render::{MATERIAL_VERTEX_BUFFERS, MaterialMaps, RenderDevice},
};

use super::{History, LINEAR_FORMAT, MOTION_LAYOUT, target, texture, uniform};

const SETTINGS_BINDING: u32 = 1;

pub(in crate::viewport) fn supported(
    render: &RenderDevice,
    frame: Frame<'_>,
    visualize_motion: bool,
) -> bool {
    let limits = render.device.limits();
    if limits.max_bind_groups < 4
        || limits.max_vertex_attributes < 15
        || limits.max_inter_stage_shader_variables < 12
    {
        return false;
    }
    for draw in frame.draws.iter().filter(|draw| {
        draw.texture.is_some() && (!visualize_motion || draw.alpha != AlphaMode::Blend)
    }) {
        let variant = Variant::new(draw);
        if limits.max_vertex_buffers < variant.buffer_count() as u32
            || (variant.detailed
                && (limits.max_bindings_per_bind_group < 6
                    || limits.max_sampled_textures_per_shader_stage < 6
                    || limits.max_samplers_per_shader_stage < 5))
            || limits.max_samplers_per_shader_stage < 2
        {
            return false;
        }
    }
    visualize_motion
        || !frame
            .draws
            .iter()
            .any(|draw| draw.alpha == AlphaMode::Blend)
        || attachments::supports_format(
            &render.adapter,
            &render.device,
            render.color_format,
            |info| {
                info.flags
                    .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
            },
        )
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Variant {
    detailed: bool,
    separate_uvs: bool,
    alpha: AlphaMode,
}

impl Variant {
    fn new(draw: &Draw) -> Self {
        Self {
            detailed: matches!(draw.texture, Some(DrawTexture::DetailedMaterial { .. })),
            separate_uvs: draw.has_separate_uvs(),
            alpha: draw.alpha.for_samples(1),
        }
    }

    fn has_details(self) -> bool {
        self.detailed || self.alpha.is_masked()
    }

    fn buffer_count(self) -> usize {
        2 + usize::from(self.has_details()) + usize::from(self.separate_uvs)
    }

    fn vertex_entry(self) -> &'static str {
        match (self.detailed, self.separate_uvs, self.alpha.is_masked()) {
            (true, false, _) => "vs_temporal_detail",
            (true, true, _) => "vs_temporal_uv_detail",
            (false, false, false) => "vs_temporal_material",
            (false, true, false) => "vs_temporal_uv_material",
            (false, false, true) => "vs_temporal_mask",
            (false, true, true) => "vs_temporal_uv_mask",
        }
    }

    fn fragment_entry(self) -> &'static str {
        match (self.detailed, self.alpha == AlphaMode::Blend) {
            (false, false) => "fs_temporal_material",
            (true, false) => "fs_temporal_detail",
            (false, true) => "fs_temporal_blend",
            (true, true) => "fs_temporal_blend_detail",
        }
    }
}

pub(super) struct Inputs<const N: usize> {
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) groups: [wgpu::BindGroup; N],
}

pub(super) struct SurfacePass {
    shader: wgpu::ShaderModule,
    raster: Inputs<2>,
    blend: Option<Inputs<1>>,
    pipelines: HashMap<Variant, wgpu::RenderPipeline>,
}

impl SurfacePass {
    pub(super) fn new(
        device: &wgpu::Device,
        settings: &wgpu::Buffer,
        history: &[History; 2],
    ) -> Result<Self> {
        gpu_errors(
            device,
            "creating viewport temporal material resources",
            || Self {
                shader: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Viewport temporal material shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        format!(
                            "{}\n{}",
                            zeph_rhi::MATERIAL_SHADER,
                            concat!(
                                include_str!("../../../shaders/viewport/reprojection.wgsl"),
                                include_str!("../../../shaders/viewport/temporal/settings.wgsl"),
                                include_str!("../../../shaders/viewport/temporal/motion.wgsl"),
                                include_str!("../../../shaders/viewport/temporal/surfaces.wgsl"),
                            ),
                        )
                        .into(),
                    ),
                }),
                raster: Inputs::<2>::new(device, settings, [&history[0].depth, &history[1].depth]),
                blend: None,
                pipelines: HashMap::new(),
            },
        )
    }

    pub(super) fn prepare(
        &mut self,
        render: &mut RenderDevice,
        settings: &wgpu::Buffer,
        frame: Frame<'_>,
        visualize_motion: bool,
    ) -> Result<()> {
        let device = &render.device;
        for draw in frame.draws {
            if visualize_motion && draw.alpha == AlphaMode::Blend {
                continue;
            }
            let Some(texture) = draw.texture else {
                continue;
            };
            let variant = Variant::new(draw);
            let maps = MaterialMaps::new(texture);
            maps.prepare(device, &mut render.textures)?;
            let Entry::Vacant(slot) = self.pipelines.entry(variant) else {
                continue;
            };
            let inputs_layout = if variant.alpha == AlphaMode::Blend {
                if self.blend.is_none() {
                    self.blend = Some(gpu_errors(
                        device,
                        "creating viewport temporal blend bindings",
                        || Inputs::<1>::new(device, settings),
                    )?);
                }
                &self.blend.as_ref().unwrap().layout
            } else {
                &self.raster.layout
            };
            let texture_layout = render.textures.layout().clone();
            let detail_layout = if variant.detailed {
                Some(render.textures.detail_layout(device)?)
            } else {
                None
            };
            slot.insert(gpu_errors(
                device,
                "creating viewport temporal material pipeline",
                || {
                    material_pipeline(
                        device,
                        &self.shader,
                        variant,
                        render.color_format,
                        [
                            Some(&texture_layout),
                            Some(&texture_layout),
                            detail_layout,
                            Some(inputs_layout),
                        ],
                    )
                },
            )?);
        }
        Ok(())
    }

    pub(super) fn draw(
        &self,
        render: &RenderDevice,
        pass: &mut wgpu::RenderPass<'_>,
        draw: &Draw,
        previous: usize,
    ) {
        let variant = Variant::new(draw);
        pass.set_pipeline(&self.pipelines[&variant]);
        MaterialMaps::new(draw.texture.unwrap()).bind(pass, &render.textures);
        let group = if variant.alpha == AlphaMode::Blend {
            &self.blend.as_ref().unwrap().groups[0]
        } else {
            &self.raster.groups[previous]
        };
        pass.set_bind_group(3, group, &[]);
        if variant.has_details() {
            pass.set_vertex_buffer(2, render.detail_buffer().slice(..));
        }
        if variant.separate_uvs {
            pass.set_vertex_buffer(
                2 + u32::from(variant.has_details()),
                render.material_uv_buffer().slice(..),
            );
        }
        pass.draw(
            draw.first_vertex..draw.first_vertex + draw.vertex_count,
            0..1,
        );
    }
}

impl Inputs<2> {
    pub(super) fn new(
        device: &wgpu::Device,
        settings: &wgpu::Buffer,
        depths: [&wgpu::TextureView; 2],
    ) -> Self {
        let depth_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Viewport temporal textured input layout"),
            entries: &[
                depth_entry,
                settings_entry(wgpu::ShaderStages::VERTEX_FRAGMENT),
            ],
        });
        let groups = depths.map(|depth| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Viewport temporal textured input"),
                layout: &layout,
                entries: &[texture(0, depth), uniform(SETTINGS_BINDING, settings)],
            })
        });
        Self { layout, groups }
    }
}

impl Inputs<1> {
    fn new(device: &wgpu::Device, settings: &wgpu::Buffer) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Viewport temporal blend input layout"),
            entries: &[settings_entry(wgpu::ShaderStages::VERTEX)],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Viewport temporal blend input"),
            layout: &layout,
            entries: &[uniform(SETTINGS_BINDING, settings)],
        });
        Self {
            layout,
            groups: [group],
        }
    }
}

fn settings_entry(visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: SETTINGS_BINDING,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn material_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    variant: Variant,
    output_format: wgpu::TextureFormat,
    bind_group_layouts: [Option<&wgpu::BindGroupLayout>; 4],
) -> wgpu::RenderPipeline {
    let [base, mut detail, mut uvs] = MATERIAL_VERTEX_BUFFERS;
    let motion_attributes = [
        wgpu::VertexAttribute {
            shader_location: 13,
            ..MOTION_LAYOUT.attributes[0]
        },
        wgpu::VertexAttribute {
            shader_location: 14,
            ..MOTION_LAYOUT.attributes[1]
        },
    ];
    let motion = wgpu::VertexBufferLayout {
        attributes: &motion_attributes,
        ..MOTION_LAYOUT
    };
    if !variant.detailed {
        detail.attributes = &detail.attributes[3..];
        uvs.attributes = &uvs.attributes[..1];
    }
    let layouts = [
        base,
        motion,
        if variant.has_details() {
            detail
        } else {
            uvs.clone()
        },
        uvs,
    ];
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Viewport temporal material pipeline layout"),
        bind_group_layouts: &bind_group_layouts,
        immediate_size: 0,
    });
    let blended = variant.alpha == AlphaMode::Blend;
    let (targets, fragment_constants): (&[_], &[_]) = if blended {
        (
            &[Some(wgpu::ColorTargetState {
                format: output_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            &[],
        )
    } else {
        (
            &[target(LINEAR_FORMAT), target(LINEAR_FORMAT)],
            &[(
                "temporal_masked",
                f64::from(u8::from(variant.alpha.is_masked())),
            )],
        )
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Viewport temporal material pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(variant.vertex_entry()),
            compilation_options: Default::default(),
            buffers: &layouts[..variant.buffer_count()],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(!blended),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(variant.fragment_entry()),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: fragment_constants,
                ..Default::default()
            },
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}
