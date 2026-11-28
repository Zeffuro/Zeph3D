use anyhow::Result;
use zeph_rhi::{AlphaMode, Draw};

use super::{AoShade, HDR_FORMAT, composition::WorldSprites, pipeline::geometry_pipeline};
use crate::{gpu_errors, render::MATERIAL_VERTEX_BUFFERS, texture::Textures};

pub(crate) struct DrawGeometry<'a> {
    pub(crate) vertices: &'a wgpu::Buffer,
    pub(crate) material_buffers: Option<[&'a wgpu::Buffer; 2]>,
    pub(crate) textures: &'a Textures,
}

#[derive(Default)]
pub(super) struct MaterialPipelines {
    shadows: [Option<wgpu::RenderPipeline>; 3],
    surface: Option<wgpu::RenderPipeline>,
    shades: [Option<[wgpu::RenderPipeline; 2]>; 2],
    opaque_depth_shade: Option<wgpu::RenderPipeline>,
    coverage: [Option<wgpu::RenderPipeline>; 2],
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
        velocity_shade: Option<&'a wgpu::RenderPipeline>,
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
        (samples, coverage, ao): (u32, bool, AoShade),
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
        if ao.enabled() && self.surface.is_none() {
            self.surface = Some(gpu_errors(
                device,
                "creating wgpu HDR material AO fill",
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
        if ao == AoShade::OpaqueDepth {
            if self.opaque_depth_shade.is_none() {
                self.opaque_depth_shade = Some(gpu_errors(
                    device,
                    "creating opaque HDR material AO depth shade",
                    || {
                        create(
                            "vs_hdr_material",
                            "fs_hdr_material_ao_depth",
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
        let ao = ao.enabled();
        let shade = &mut self.shades[usize::from(ao)];
        if shade.is_none() {
            let fragment = if ao {
                "fs_hdr_material_ao"
            } else {
                "fs_hdr_material"
            };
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
            let sprite = draw.hdr_world_sprite();
            let pipeline = match bindings {
                Some(_) if geometry.material_buffers.is_some() => self.pipeline(stage, draw.alpha),
                _ if draw.is_hdr_world_guide() => world_guides,
                _ if sprite.is_some() => world_sprites.map(|sprites| sprites.pipeline(draw.alpha)),
                _ if draw.is_particle() => particles,
                _ => None,
            };
            let Some(pipeline) = pipeline else { continue };
            if last_pipeline != Some(pipeline) {
                pass.set_pipeline(pipeline);
                last_pipeline = Some(pipeline);
            }
            if let Some(bindings) = bindings {
                pass.set_bind_group(3, geometry.textures.lighting_material(bindings), &[]);
            } else if let Some(texture) = sprite {
                WorldSprites::bind(pass, geometry, texture);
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
        alpha: AlphaMode,
    ) -> Option<&'a wgpu::RenderPipeline> {
        if let MaterialPass::Shade {
            ao,
            phase,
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
                _ => velocity_shade.unwrap_or(if alpha == AlphaMode::Coverage {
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

pub(super) fn coverage_fragment(ao: bool) -> &'static str {
    if ao {
        "fs_hdr_coverage_ao"
    } else {
        "fs_hdr_coverage"
    }
}
