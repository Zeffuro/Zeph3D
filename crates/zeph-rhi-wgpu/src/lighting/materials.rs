use anyhow::Result;
use zeph_rhi::{AlphaMode, Draw, radiance_3d::Plan};

use super::{
    AoShade, HDR_FORMAT, composition::WorldSprites, pipeline::geometry_pipeline,
    velocity::VelocityShade,
};
use crate::{
    gpu_errors,
    render::{MATERIAL_VERTEX_BUFFERS, radiance_3d::VERTEX_STRIDE},
    texture::Textures,
};

const MATERIAL_RADIANCE_SLOT: u32 = MATERIAL_VERTEX_BUFFERS.len() as u32;
const MATERIAL_RADIANCE_STRIDE: u64 = 2 * VERTEX_STRIDE;
pub(super) const RADIANCE_VERTEX_BUFFERS: [wgpu::VertexBufferLayout<'static>; 4] = {
    let [vertices, details, uvs] = MATERIAL_VERTEX_BUFFERS;
    [
        vertices,
        details,
        uvs,
        wgpu::VertexBufferLayout {
            array_stride: MATERIAL_RADIANCE_STRIDE,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 13,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: VERTEX_STRIDE,
                    shader_location: 14,
                },
            ],
        },
    ]
};

pub(crate) struct DrawGeometry<'a> {
    pub(crate) vertices: &'a wgpu::Buffer,
    pub(crate) material_buffers: Option<[&'a wgpu::Buffer; 2]>,
    pub(crate) textures: &'a Textures,
}

#[derive(Clone, Copy)]
pub(super) struct MaterialRadiance<'a> {
    vertices: wgpu::BufferSlice<'a>,
    vertex_count: u32,
}

impl<'a> MaterialRadiance<'a> {
    pub(super) fn new(buffer: &'a wgpu::Buffer, plan: &Plan) -> Option<Self> {
        let vertex_count = plan.material_vertex_count();
        (vertex_count != 0).then(|| {
            let offset = plan.material_vertex_offset();
            Self {
                vertices: buffer
                    .slice(offset..offset + u64::from(vertex_count) * MATERIAL_RADIANCE_STRIDE),
                vertex_count,
            }
        })
    }
}

#[derive(Default)]
pub(super) struct MaterialPipelines {
    shadows: [Option<wgpu::RenderPipeline>; 3],
    surface: Option<wgpu::RenderPipeline>,
    shades: [Option<[wgpu::RenderPipeline; 2]>; 2],
    opaque_depth_shade: Option<wgpu::RenderPipeline>,
    coverage: [Option<wgpu::RenderPipeline>; 2],
    radiance_shades: [Option<wgpu::RenderPipeline>; 3],
    radiance_coverage: [Option<wgpu::RenderPipeline>; 2],
}

#[derive(Clone, Copy)]
pub(super) enum ShadePhase {
    Combined,
    Opaque,
    Composition,
}

#[derive(Clone, Copy)]
pub(super) enum MaterialPass<'a> {
    Shadow {
        far: bool,
    },
    LocalShadow {
        face: u32,
        static_seed: bool,
    },
    Surface,
    Shade {
        ao: AoShade,
        phase: ShadePhase,
        radiance: Option<MaterialRadiance<'a>>,
        indexed_radiance: bool,
        velocity_shade: Option<&'a VelocityShade>,
        world_guides: Option<&'a wgpu::RenderPipeline>,
        world_sprites: Option<&'a WorldSprites>,
        particles: Option<&'a wgpu::RenderPipeline>,
    },
}

impl MaterialPipelines {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        shade_layouts: [Option<&wgpu::BindGroupLayout>; 4],
        cascaded: bool,
        local_shadows: bool,
        (samples, coverage, ao, uses_surface, radiance): (u32, bool, AoShade, bool, bool),
    ) -> Result<()> {
        let [scene, _, _, materials] = shade_layouts;
        let geometry_layouts = [scene, None, None, materials];
        let create = |vertex, fragment, format, layouts: &[_], alpha, samples| {
            geometry_pipeline(
                device,
                shader,
                layouts,
                (vertex, &MATERIAL_VERTEX_BUFFERS),
                Some((fragment, format)),
                Some(alpha),
                samples,
            )
        };
        let shadow_entries = [
            ("vs_hdr_shadow", true),
            ("vs_hdr_shadow_far", cascaded),
            ("vs_hdr_local_shadow", local_shadows),
        ];
        for (slot, (entry, active)) in self.shadows.iter_mut().zip(shadow_entries) {
            if active && slot.is_none() {
                *slot = Some(gpu_errors(
                    device,
                    "creating wgpu HDR material shadow",
                    || {
                        create(
                            entry,
                            "fs_hdr_shadow",
                            None,
                            &geometry_layouts,
                            AlphaMode::Opaque,
                            1,
                        )
                    },
                )?);
            }
        }
        if uses_surface && self.surface.is_none() {
            self.surface = Some(gpu_errors(
                device,
                "creating wgpu HDR material surface fill",
                || {
                    create(
                        "vs_hdr_material",
                        "fs_hdr_surface",
                        Some(HDR_FORMAT),
                        &geometry_layouts,
                        AlphaMode::Opaque,
                        1,
                    )
                },
            )?);
        }
        if radiance {
            self.prepare_radiance(device, shader, &shade_layouts, (samples, coverage, ao))?;
        }
        if ao == AoShade::OpaqueDepth {
            if self.opaque_depth_shade.is_none() {
                self.opaque_depth_shade = Some(gpu_errors(
                    device,
                    "creating opaque HDR material AO depth shade",
                    || {
                        create(
                            "vs_hdr_material",
                            shade_fragment(ao),
                            Some(HDR_FORMAT),
                            &shade_layouts,
                            AlphaMode::Opaque,
                            1,
                        )
                    },
                )?);
            }
            return Ok(());
        }
        let fragment = shade_fragment(ao);
        let ao = ao.enabled();
        let shade = &mut self.shades[usize::from(ao)];
        if shade.is_none() {
            *shade = Some(gpu_errors(
                device,
                "creating wgpu HDR material shade",
                || {
                    [AlphaMode::Opaque, AlphaMode::Blend].map(|alpha| {
                        create(
                            "vs_hdr_material",
                            fragment,
                            Some(HDR_FORMAT),
                            &shade_layouts,
                            alpha,
                            samples,
                        )
                    })
                },
            )?);
        }
        let slot = &mut self.coverage[usize::from(ao)];
        if coverage && slot.is_none() {
            *slot = Some(gpu_errors(
                device,
                "creating wgpu HDR material coverage pipeline",
                || {
                    create(
                        "vs_hdr_material",
                        coverage_fragment(ao),
                        Some(HDR_FORMAT),
                        &shade_layouts,
                        AlphaMode::Coverage,
                        samples,
                    )
                },
            )?);
        }
        Ok(())
    }

    fn prepare_radiance(
        &mut self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        layouts: &[Option<&wgpu::BindGroupLayout>; 4],
        (samples, coverage, ao): (u32, bool, AoShade),
    ) -> Result<()> {
        let create = |fragment, alpha| {
            geometry_pipeline(
                device,
                shader,
                layouts,
                ("vs_hdr_material_radiance", &RADIANCE_VERTEX_BUFFERS),
                Some((fragment, Some(HDR_FORMAT))),
                Some(alpha),
                samples,
            )
        };
        let solid = &mut self.radiance_shades[ao.index()];
        if solid.is_none() {
            *solid = Some(gpu_errors(
                device,
                "creating wgpu HDR material radiance shade",
                || create(shade_fragment(ao), AlphaMode::Opaque),
            )?);
        }
        let coverage_slot = &mut self.radiance_coverage[usize::from(ao.enabled())];
        if coverage && ao != AoShade::OpaqueDepth && coverage_slot.is_none() {
            *coverage_slot = Some(gpu_errors(
                device,
                "creating wgpu HDR material radiance coverage",
                || create(coverage_fragment(ao.enabled()), AlphaMode::Coverage),
            )?);
        }
        Ok(())
    }

    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        geometry: &DrawGeometry<'_>,
        draws: &[Draw],
        stage: MaterialPass<'_>,
    ) {
        let (world_guides, world_sprites, particles) = match stage {
            MaterialPass::Shade {
                world_guides,
                world_sprites,
                particles,
                ..
            } => (world_guides, world_sprites, particles),
            _ => (None, None, None),
        };
        if let Some(buffers) = geometry.material_buffers {
            for (slot, buffer) in buffers.iter().enumerate() {
                pass.set_vertex_buffer(1 + slot as u32, buffer.slice(..));
            }
            if let MaterialPass::Shade {
                radiance: Some(radiance),
                ..
            } = stage
            {
                pass.set_vertex_buffer(MATERIAL_RADIANCE_SLOT, radiance.vertices);
            }
        } else if world_guides.is_none() && world_sprites.is_none() && particles.is_none() {
            return;
        }
        pass.set_vertex_buffer(0, geometry.vertices.slice(..));
        let instance = match stage {
            MaterialPass::LocalShadow { face, .. } => face,
            _ => 0,
        };
        let mut last_pipeline = None;
        for draw in draws {
            let bindings = draw.lighting_material_bindings();
            let sprite = draw.hdr_world_sprite_mode();
            let pipeline = match bindings {
                Some(_) if geometry.material_buffers.is_some() => self.pipeline(stage, draw),
                _ if draw.is_hdr_world_guide() => world_guides,
                _ if draw.is_particle() => particles,
                _ => world_sprites
                    .zip(sprite)
                    .map(|(sprites, mode)| sprites.pipeline(mode)),
            };
            let Some(pipeline) = pipeline else { continue };
            if last_pipeline != Some(pipeline) {
                pass.set_pipeline(pipeline);
                last_pipeline = Some(pipeline);
            }
            if let Some(bindings) = bindings {
                pass.set_bind_group(3, geometry.textures.lighting_material(bindings), &[]);
            } else if let Some(texture) = draw.hdr_world_sprite() {
                WorldSprites::bind(pass, geometry.textures, draw, texture);
            }
            pass.draw(
                draw.first_vertex..draw.first_vertex + draw.vertex_count,
                instance..instance + 1,
            );
        }
    }

    fn pipeline<'a>(
        &'a self,
        stage: MaterialPass<'a>,
        draw: &Draw,
    ) -> Option<&'a wgpu::RenderPipeline> {
        let alpha = draw.alpha;
        if let MaterialPass::Shade {
            ao,
            phase,
            radiance,
            velocity_shade,
            ..
        } = stage
        {
            let blended = alpha == AlphaMode::Blend;
            if matches!(phase, ShadePhase::Opaque) && blended
                || matches!(phase, ShadePhase::Composition) && !blended
            {
                return None;
            }
            if !blended
                && radiance.is_some_and(|radiance| {
                    draw.first_vertex
                        .checked_add(draw.vertex_count)
                        .is_some_and(|end| end <= radiance.vertex_count)
                })
            {
                if let Some(pipeline) =
                    velocity_shade.and_then(|shade| shade.material_radiance.as_ref())
                {
                    return Some(pipeline);
                }
                let solid = self.radiance_shades[ao.index()]
                    .as_ref()
                    .expect("prepared wgpu HDR material radiance shade");
                return Some(
                    if alpha == AlphaMode::Coverage && ao != AoShade::OpaqueDepth {
                        self.radiance_coverage[usize::from(ao.enabled())]
                            .as_ref()
                            .unwrap_or(solid)
                    } else {
                        solid
                    },
                );
            }
            if ao == AoShade::OpaqueDepth {
                debug_assert!(alpha == AlphaMode::Opaque);
                return Some(
                    self.opaque_depth_shade
                        .as_ref()
                        .expect("prepared opaque HDR material AO depth shade"),
                );
            }
            let ao = ao.enabled();
            let [solid, blend] = self.shades[usize::from(ao)]
                .as_ref()
                .expect("prepared wgpu HDR material shade");
            let pipeline = match alpha {
                AlphaMode::Blend => blend,
                _ => velocity_shade
                    .and_then(|shade| shade.material.as_ref())
                    .unwrap_or(if alpha == AlphaMode::Coverage {
                        self.coverage[usize::from(ao)].as_ref().unwrap_or(solid)
                    } else {
                        solid
                    }),
            };
            return Some(pipeline);
        }
        if alpha == AlphaMode::Blend {
            return None;
        }
        let slot = match stage {
            MaterialPass::Shadow { far } => &self.shadows[usize::from(far)],
            MaterialPass::LocalShadow { .. } => &self.shadows[2],
            MaterialPass::Surface => &self.surface,
            MaterialPass::Shade { .. } => unreachable!(),
        };
        Some(
            slot.as_ref()
                .expect("prepared wgpu HDR material geometry pipeline"),
        )
    }
}

fn shade_fragment(ao: AoShade) -> &'static str {
    match ao {
        AoShade::Off => "fs_hdr_material",
        AoShade::Positions => "fs_hdr_material_ao",
        AoShade::OpaqueDepth => "fs_hdr_material_ao_depth",
    }
}

pub(super) fn coverage_fragment(ao: bool) -> &'static str {
    if ao {
        "fs_hdr_coverage_ao"
    } else {
        "fs_hdr_coverage"
    }
}
