use anyhow::{Context, Result};
use zeph_rhi::{
    Draw, Frame, HdrTemporalInputs, HdrWorldSpriteMode, IndexedTransparency, LightingPlan,
    LightingStage, graph::CompiledGraph,
};

use super::{
    AoShade, DrawGeometry, Lighting, MaterialPass, ShadePhase, depth_attachment,
    materials::MaterialRadiance, radiance::FlatDraw, shadow_tile,
};
use crate::{
    ascii::AsciiResolve,
    attachments::color_attachment,
    fxaa::Fxaa,
    render::radiance_3d::{ShadeCache, VERTEX_STRIDE},
    texture::Textures,
    timing::Timing,
    visibility::{IndexedGeometry, IndexedShadeSubmission, Visibility},
    weighted,
};

pub(crate) enum FrameGeometry<'a> {
    Stream(DrawGeometry<'a>),
    Indexed(IndexedGeometry<'a>),
}

type EncodeTemporal<'a> = dyn Fn(&mut wgpu::CommandEncoder, LightingStage, &wgpu::TextureView) + 'a;

#[cfg(windows)]
type EncodeUpscale<'a> =
    dyn Fn(&mut wgpu::CommandEncoder, &wgpu::TextureView) -> Result<wgpu::TextureView> + 'a;

pub(crate) struct HdrTemporalPass<'a> {
    pub(crate) encode: &'a EncodeTemporal<'a>,
    #[cfg(windows)]
    pub(crate) upscale: Option<&'a EncodeUpscale<'a>>,
    pub(crate) inputs: HdrTemporalInputs,
    pub(crate) upload: &'a dyn Fn(),
    pub(crate) velocity: bool,
    pub(crate) indexed_motion: Option<(&'a wgpu::TextureView, usize)>,
    pub(crate) visualize_motion: bool,
}

pub(crate) struct LightingOutput<'a> {
    pub device: &'a wgpu::Device,
    pub output: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    pub ascii: Option<AsciiResolve<'a>>,
    pub sample_depth: bool,
    pub weighted: Option<&'a weighted::Targets>,
    pub fxaa: Option<&'a Fxaa>,
    pub temporal: Option<&'a HdrTemporalPass<'a>>,
    pub radiance: Option<&'a mut ShadeCache>,
    pub cull: Option<&'a Visibility>,
    pub ray_shadows: bool,
    pub skip_directional: bool,
    pub overlay: Option<(&'a wgpu::Buffer, &'a Textures)>,
    pub indexed_sprites: Option<(&'a wgpu::Buffer, &'a Textures)>,
    pub terrain: Option<(u32, &'a wgpu::BindGroup)>,
    pub shade_submission: Option<&'a mut Option<IndexedShadeSubmission>>,
}

impl Lighting {
    pub(crate) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        LightingOutput {
            device,
            output,
            depth,
            ascii,
            sample_depth,
            weighted,
            fxaa,
            temporal,
            mut radiance,
            cull,
            ray_shadows,
            skip_directional,
            overlay,
            indexed_sprites,
            terrain,
            mut shade_submission,
        }: LightingOutput<'_>,
        frame: Frame<'_>,
        geometry: Option<FrameGeometry<'_>>,
        frame_timing: Option<&Timing>,
        plan: &'static LightingPlan,
    ) -> Result<Option<&'static CompiledGraph>> {
        zeph_profile::scope!("wgpu HDR record commands");
        let lighting = frame.lighting.expect("lighting frame was uploaded");
        let vertices = lighting.vertices.len() as u32;
        let [r, g, b, a] = lighting.shade_clear(frame.clear).map(f64::from);
        let clear = wgpu::Color { r, g, b, a };
        let (atlas, shadow_map, shade_group, resolve_group) = if lighting.uses_cascaded_shadows() {
            let atlas = self
                .shadow_atlas
                .as_ref()
                .expect("shadow atlas was prepared");
            let resolve = self
                .targets
                .atlas_resolve_group
                .as_ref()
                .expect("atlas resolve group was prepared");
            (Some(atlas), &atlas.view, &atlas.shade_group, resolve)
        } else {
            (
                None,
                &self.shadow_map,
                &self.shade_group,
                &self.targets.resolve_group,
            )
        };
        let side = shadow_map.texture().height();
        let refresh_tile = self.directional_tile_to_refresh();
        let bloom = if lighting.uses_bloom() {
            Some(self.bloom.as_ref().expect("bloom resources were prepared"))
        } else {
            None
        };
        let screen_edges = plan.supports_screen_edges() && lighting.uses_screen_edges();
        let opaque_surface = (lighting.uses_ao() || screen_edges)
            .then(|| self.surface.as_deref().expect("prepared opaque surface"));
        let surface = opaque_surface.filter(|_| lighting.uses_ao());
        let screen_ao = surface.and_then(|s| s.screen.as_ref());
        let opaque_ao_depth = plan.samples_opaque_ao_depth();
        let ao = match (surface, opaque_ao_depth) {
            (Some(_), true) => AoShade::OpaqueDepth,
            (Some(_), false) => AoShade::Positions,
            (None, _) => AoShade::Off,
        };
        let velocity_shade = temporal
            .filter(|pass| pass.velocity)
            .map(|_| self.velocity_shade(surface.is_some()));
        let shade_motion = temporal.and_then(|pass| pass.indexed_motion);
        let flat_shade = self.flat_shade(
            device,
            FlatDraw {
                vertices: terrain.map_or(0, |(count, _)| count)..vertices,
                ao,
                radiance: radiance.is_some(),
                indexed_motion: shade_motion.is_some(),
            },
            velocity_shade.and_then(|shade| shade.flat.as_ref()),
        )?;
        let local = lighting.uses_local_shadows().then(|| {
            self.local_shadows
                .as_ref()
                .expect("local shadow atlas was prepared")
        });
        let decal_group = self
            .material_decals
            .as_ref()
            .and_then(super::MaterialDecals::group);
        let shade_group = if let Some(group) = decal_group {
            group
        } else if let Some(environment) = lighting.environment {
            self.environment_shade_group(&lighting, environment)
        } else {
            local.map_or(shade_group, |local| local.shade_group(atlas.is_some()))
        };
        let timing = frame_timing.map(|timing| {
            timing.set_hdr_screen_edges(screen_edges);
            (timing, timing.lighting_query_indices(lighting))
        });
        let shade_weighted = weighted.filter(|_| temporal.is_none());
        let world_guides = self
            .world_guides
            .as_ref()
            .filter(|_| lighting.shows_world_guides());
        let particles = self
            .particles
            .as_ref()
            .filter(|_| lighting.shows_particles());
        let mut composition_depth = None;
        let mut radiance_vertices = None;
        #[cfg(windows)]
        let mut upscaled_resolve = None;
        for (stage, _) in plan.steps() {
            #[cfg(windows)]
            let resolve_group = {
                if matches!(stage, LightingStage::Bloom | LightingStage::ToneMap)
                    && upscaled_resolve.is_none()
                    && let Some(upscale) = temporal.and_then(|pass| pass.upscale)
                {
                    let source = upscale(encoder, &self.targets.hdr)?;
                    upscaled_resolve = Some(super::resolve_textures(
                        device,
                        &self.resolve_layout,
                        &source,
                        shadow_map,
                    ));
                }
                upscaled_resolve.as_ref().unwrap_or(resolve_group)
            };
            let composing = stage == LightingStage::TemporalLayers;
            let draw_edges = screen_edges && stage == LightingStage::Shade;
            let (label, index, pipeline, color, depth_stencil, group) = match stage {
                LightingStage::Upload => {
                    if let Some(temporal) = temporal {
                        (temporal.upload)();
                    }
                    continue;
                }
                LightingStage::Radiance3d => {
                    let cache = radiance
                        .as_deref_mut()
                        .context("missing wgpu 3D radiance cache")?;
                    let plan = lighting
                        .radiance_3d
                        .context("missing wgpu 3D radiance plan")?;
                    radiance_vertices = Some((plan, cache.record(device, encoder, plan)?));
                    continue;
                }
                LightingStage::Cull => {
                    cull.expect("prepared HDR visibility culler").encode(
                        encoder,
                        frame,
                        frame_timing,
                    );
                    continue;
                }
                LightingStage::Shadow if skip_directional => continue,
                LightingStage::Shadow => (
                    "Directional shadow",
                    0,
                    Some(&self.shadow),
                    None,
                    Some({
                        let mut depth = depth_attachment(shadow_map, wgpu::StoreOp::Store);
                        if refresh_tile.is_some() {
                            depth.depth_ops.as_mut().unwrap().load = wgpu::LoadOp::Load;
                        }
                        depth
                    }),
                    None,
                ),
                LightingStage::LocalShadow => {
                    self.encode_local_shadows(
                        encoder,
                        frame,
                        geometry.as_ref(),
                        timing.as_ref().map(|(timing, indices)| {
                            (*timing, indices[5].expect("active local shadow timestamp"))
                        }),
                    );
                    continue;
                }
                LightingStage::Shade => (
                    "HDR shade",
                    1,
                    flat_shade,
                    Some(shade_weighted.map_or_else(
                        || {
                            color_attachment(
                                &self.targets.hdr,
                                plan.resolves_msaa().then(|| {
                                    self.targets
                                        .multisampled
                                        .as_ref()
                                        .expect("prepared multisample HDR color")
                                }),
                                clear,
                            )
                        },
                        |targets| targets.opaque_attachment(clear),
                    )),
                    Some(depth_attachment(
                        depth,
                        if weighted.is_some() || temporal.is_some() || sample_depth {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    )),
                    Some(shade_group),
                ),
                LightingStage::WeightedAccumulation => {
                    let targets = weighted.expect("prepared weighted HDR targets");
                    let Some(FrameGeometry::Indexed(indexed)) = &geometry else {
                        unreachable!("weighted HDR requires indexed geometry");
                    };
                    targets.accumulate(
                        encoder,
                        depth,
                        temporal.is_some() || sample_depth,
                        |pass| {
                            pass.set_bind_group(1, shade_group, &[]);
                            if let Some(surface) = surface {
                                pass.set_bind_group(2, &surface.group, &[]);
                            }
                            self.draw_indexed_blends(
                                pass,
                                indexed,
                                frame.draws,
                                surface.is_some(),
                                IndexedTransparency::Weighted,
                            );
                        },
                    );
                    continue;
                }
                LightingStage::WeightedResolve => {
                    let timestamps = timing
                        .as_ref()
                        .filter(|_| temporal.is_none())
                        .map(|(timing, indices)| timing.pass_end(indices[1].unwrap()));
                    weighted.expect("prepared weighted HDR targets").resolve(
                        encoder,
                        &self.targets.hdr,
                        timestamps,
                    );
                    continue;
                }
                LightingStage::TemporalDepthCopy => {
                    let target = self
                        .targets
                        .temporal_composition_depth
                        .as_ref()
                        .expect("prepared HDR temporal composition depth");
                    encoder.copy_texture_to_texture(
                        depth.texture().as_image_copy(),
                        target.texture().as_image_copy(),
                        depth.texture().size(),
                    );
                    composition_depth = Some(target);
                    continue;
                }
                LightingStage::TemporalResolve | LightingStage::TemporalCompose => {
                    let temporal = temporal.expect("temporal resolve is prepared");
                    let target = weighted.map_or(&self.targets.hdr, weighted::Targets::opaque_view);
                    (temporal.encode)(encoder, stage, target);
                    continue;
                }
                LightingStage::MotionReproject | LightingStage::MotionDisplay => {
                    let motion = temporal.expect("motion diagnostics are prepared");
                    (motion.encode)(encoder, stage, output);
                    continue;
                }
                LightingStage::TemporalLayers => (
                    "HDR temporal transparency",
                    1,
                    None,
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.targets.hdr,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassDepthStencilAttachment {
                        view: composition_depth.unwrap_or(depth),
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: if composition_depth.is_some() {
                                wgpu::StoreOp::Discard
                            } else {
                                wgpu::StoreOp::Store
                            },
                        }),
                        stencil_ops: None,
                    }),
                    Some(shade_group),
                ),
                LightingStage::ToneMap => (
                    "HDR resolve",
                    2,
                    Some(bloom.map_or(&self.resolve, |bloom| &bloom.resolve)),
                    Some(color_attachment(
                        fxaa.map_or(output, Fxaa::source),
                        None,
                        wgpu::Color::BLACK,
                    )),
                    None,
                    Some(resolve_group),
                ),
                LightingStage::Fxaa => {
                    let mut pass = fxaa.expect("prepared HDR FXAA filter").encode(
                        encoder,
                        output,
                        true,
                        timing.as_ref().map(|(timing, indices)| {
                            timing.pass_end(indices[2].expect("active HDR resolve timestamp"))
                        }),
                    );
                    if ascii.is_none()
                        && let Some(overlay) = overlay
                    {
                        pass.set_bind_group(0, &self.scene_group, &[]);
                        self.overlays
                            .draw(&mut pass, overlay, frame.hdr_composition_draws());
                    }
                    continue;
                }
                LightingStage::Bloom => {
                    let bloom = bloom.expect("bloom stage has prepared resources");
                    (
                        "HDR bloom",
                        3,
                        Some(&bloom.extract),
                        Some(color_attachment(&bloom.view, None, wgpu::Color::BLACK)),
                        None,
                        Some(resolve_group),
                    )
                }
                LightingStage::Surface => {
                    let surface = opaque_surface.expect("surface stage has prepared resources");
                    (
                        "HDR opaque surface",
                        4,
                        self.ao_inverse.is_none().then_some(&surface.fill),
                        Some(color_attachment(
                            &surface.position,
                            None,
                            wgpu::Color::TRANSPARENT,
                        )),
                        Some(depth_attachment(
                            surface.depth(),
                            if ray_shadows || opaque_ao_depth {
                                wgpu::StoreOp::Store
                            } else {
                                wgpu::StoreOp::Discard
                            },
                        )),
                        None,
                    )
                }
                LightingStage::RayShadowMask => {
                    self.encode_ray_shadows(encoder);
                    continue;
                }
                LightingStage::Ascii => {
                    ascii.expect("prepared ASCII resolve").encode(encoder);
                    continue;
                }
                LightingStage::AsciiOverlay => {
                    let mut pass = ascii
                        .expect("prepared ASCII resolve")
                        .begin_overlay(encoder);
                    pass.set_bind_group(0, &self.scene_group, &[]);
                    self.overlays.draw(
                        &mut pass,
                        overlay.expect("prepared HDR overlay streams"),
                        frame.hdr_composition_draws(),
                    );
                    continue;
                }
                LightingStage::Readback | LightingStage::Present => break,
            };
            let indexed_motion = shade_motion.filter(|_| stage == LightingStage::Shade);
            let colors = [
                color,
                indexed_motion
                    .map(|(target, _)| color_attachment(target, None, wgpu::Color::TRANSPARENT)),
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: if indexed_motion.is_some() {
                    &colors
                } else if colors[0].is_some() {
                    &colors[..1]
                } else {
                    &[]
                },
                depth_stencil_attachment: depth_stencil,
                timestamp_writes: timing.as_ref().filter(|_| !composing).map(
                    |(timing, indices)| {
                        let index = indices[index].expect("active lighting timestamp");
                        if (stage == LightingStage::Surface && screen_ao.is_some())
                            || (stage == LightingStage::Shade && shade_weighted.is_some())
                            || (stage == LightingStage::ToneMap && fxaa.is_some())
                        {
                            timing.pass_start(index)
                        } else {
                            timing.pass_writes(index)
                        }
                    },
                ),
                ..Default::default()
            });
            if stage == LightingStage::Shadow && !lighting.needs_directional_shadow_depth() {
                continue;
            }
            if stage == LightingStage::Shade && lighting.shows_sky() {
                pass.set_pipeline(
                    self.sky[usize::from(indexed_motion.is_some())]
                        .as_ref()
                        .expect("prepared HDR sky pipeline"),
                );
                pass.set_bind_group(0, &self.scene_group, &[]);
                pass.set_bind_group(1, shade_group, &[]);
                pass.draw(0..3, 0..1);
            }
            if let (LightingStage::Shadow, Some(tile), Some(atlas)) = (stage, refresh_tile, atlas) {
                shadow_tile(&mut pass, tile * side, 0, side);
                pass.set_pipeline(&atlas.clear);
                pass.draw(0..3, 0..1);
            }
            if let Some(pipeline) = pipeline.filter(|_| indexed_motion.is_none()) {
                pass.set_pipeline(pipeline);
            }
            pass.set_bind_group(0, &self.scene_group, &[]);
            if let Some(group) = group {
                pass.set_bind_group(1, group, &[]);
            }
            let effect_group = match stage {
                LightingStage::Shade | LightingStage::TemporalLayers => {
                    surface.map(|surface| surface.shade_group(ao))
                }
                LightingStage::ToneMap => bloom.map(|bloom| &bloom.group),
                _ => None,
            };
            if let Some(group) = effect_group {
                pass.set_bind_group(2, group, &[]);
            }
            if matches!(stage, LightingStage::ToneMap | LightingStage::Bloom) {
                pass.draw(0..3, 0..1);
                if stage == LightingStage::ToneMap
                    && fxaa.is_none()
                    && ascii.is_none()
                    && let Some(overlay) = overlay
                {
                    self.overlays
                        .draw(&mut pass, overlay, frame.hdr_composition_draws());
                }
                continue;
            }
            if let (LightingStage::Shadow, Some(_)) = (stage, atlas) {
                shadow_tile(&mut pass, 0, 0, side);
            }
            let indexed_radiance = radiance_vertices
                .as_ref()
                .filter(|(plan, _)| {
                    stage == LightingStage::Shade && !plan.indexed_lookup_words().is_empty()
                })
                .map(|(_, buffer)| buffer);
            if !composing && vertices != 0 {
                let terrain = terrain.filter(|_| stage == LightingStage::Shade);
                if let Some((_, previous_slot)) = indexed_motion {
                    let Some(FrameGeometry::Indexed(indexed)) = &geometry else {
                        unreachable!("mixed HDR motion requires an indexed batch");
                    };
                    self.draw_flat_hdr_motion(
                        &mut pass,
                        (indexed.camera, indexed_radiance),
                        surface.is_some(),
                        previous_slot,
                        (vertices, terrain),
                        temporal.is_some_and(|pass| {
                            matches!(pass.inputs, HdrTemporalInputs::Mixed { .. })
                        }),
                    );
                } else {
                    pass.set_vertex_buffer(0, self.vertices.slice(..));
                    if stage == LightingStage::Shade
                        && let Some((_, radiance)) = &radiance_vertices
                    {
                        pass.set_vertex_buffer(
                            1,
                            radiance.slice(..u64::from(vertices) * VERTEX_STRIDE),
                        );
                    }
                    let mut first_vertex = 0;
                    if let Some((count, group)) = terrain {
                        pass.set_pipeline(
                            self.terrain_shade[usize::from(radiance_vertices.is_some())]
                                [ao.index()]
                            .as_ref()
                            .expect("prepared HDR terrain pipeline"),
                        );
                        pass.set_bind_group(3, group, &[]);
                        pass.draw(0..count, 0..1);
                        first_vertex = count;
                        if first_vertex < vertices {
                            pass.set_pipeline(pipeline.expect("HDR shade pipeline"));
                        }
                    }
                    if first_vertex < vertices {
                        pass.draw(first_vertex..vertices, 0..1);
                    }
                }
            }
            if let Some(geometry) = &geometry
                && !(stage == LightingStage::Shadow && refresh_tile == Some(1))
            {
                let submission = shade_submission
                    .as_deref_mut()
                    .filter(|_| {
                        stage == LightingStage::Shade
                            && matches!(geometry, FrameGeometry::Indexed(_))
                    })
                    .map(|result| result.insert(IndexedShadeSubmission::default()));
                let material_pass = match stage {
                    LightingStage::Shadow => MaterialPass::Shadow { far: false },
                    LightingStage::Surface => MaterialPass::Surface,
                    LightingStage::Shade | LightingStage::TemporalLayers => MaterialPass::Shade {
                        ao,
                        radiance: if stage == LightingStage::Shade {
                            radiance_vertices
                                .as_ref()
                                .and_then(|(plan, buffer)| MaterialRadiance::new(buffer, plan))
                        } else {
                            None
                        },
                        indexed_radiance: indexed_radiance.is_some(),
                        velocity_shade,
                        phase: if composing {
                            ShadePhase::Composition
                        } else if temporal.is_some() || draw_edges {
                            ShadePhase::Opaque
                        } else {
                            ShadePhase::Combined
                        },
                        world_guides: world_guides
                            .filter(|_| !draw_edges && (temporal.is_none() || composing)),
                        world_sprites: (lighting.shows_world_guides()
                            && !draw_edges
                            && (temporal.is_none() || composing))
                            .then_some(&self.world_sprites),
                        particles: particles
                            .filter(|_| !draw_edges && (temporal.is_none() || composing)),
                    },
                    _ => unreachable!("expected an HDR geometry stage"),
                };
                if let Some((_, previous_slot)) = indexed_motion {
                    let FrameGeometry::Indexed(geometry) = geometry else {
                        unreachable!("indexed HDR motion requires an indexed batch");
                    };
                    self.draw_indexed_motion(
                        &mut pass,
                        geometry,
                        frame.draws,
                        surface.is_some(),
                        (previous_slot, indexed_radiance.is_some()),
                        submission,
                    );
                } else {
                    self.draw_materials(
                        &mut pass,
                        geometry,
                        frame.draws,
                        material_pass,
                        submission,
                    );
                }
            }
            if draw_edges {
                self.draw_screen_edges(&mut pass, opaque_surface.unwrap());
                pass.set_bind_group(1, shade_group, &[]);
                if let Some(surface) = surface {
                    pass.set_bind_group(2, surface.shade_group(ao), &[]);
                }
                if let Some(FrameGeometry::Stream(geometry)) = &geometry {
                    self.materials.draw(
                        &mut pass,
                        geometry,
                        frame.draws,
                        MaterialPass::Shade {
                            ao,
                            radiance: None,
                            indexed_radiance: false,
                            velocity_shade: None,
                            phase: ShadePhase::Composition,
                            world_guides,
                            world_sprites: lighting
                                .shows_world_guides()
                                .then_some(&self.world_sprites),
                            particles,
                        },
                    );
                }
            }
            if (composing || (stage == LightingStage::Shade && temporal.is_none()))
                && let Some((vertices, textures)) = indexed_sprites
            {
                for mode in [HdrWorldSpriteMode::Cutout, HdrWorldSpriteMode::Blend] {
                    self.world_sprites.draw_mode(
                        &mut pass,
                        vertices,
                        textures,
                        frame.hdr_composition_draws(),
                        mode,
                    );
                }
            }
            if (composing
                || (stage == LightingStage::Shade
                    && temporal.is_none()
                    && shade_weighted.is_none()))
                && let Some(FrameGeometry::Indexed(indexed)) = &geometry
            {
                self.draw_indexed_blends(
                    &mut pass,
                    indexed,
                    frame.draws,
                    surface.is_some(),
                    IndexedTransparency::Sorted,
                );
            }
            if let (LightingStage::Shadow, Some(atlas)) = (stage, atlas)
                && refresh_tile != Some(0)
            {
                shadow_tile(&mut pass, side, 0, side);
                if vertices != 0 {
                    pass.set_pipeline(&atlas.far);
                    pass.set_bind_group(0, &self.scene_group, &[]);
                    pass.set_vertex_buffer(0, self.vertices.slice(..));
                    pass.draw(0..vertices, 0..1);
                }
                if let Some(geometry) = &geometry {
                    self.draw_materials(
                        &mut pass,
                        geometry,
                        frame.draws,
                        MaterialPass::Shadow { far: true },
                        None,
                    );
                }
            }
            if stage == LightingStage::Surface
                && let Some(screen) = screen_ao
            {
                drop(pass);
                let writes =
                    timing
                        .as_ref()
                        .map(|(timing, indices)| wgpu::ComputePassTimestampWrites {
                            beginning_of_pass_write_index: None,
                            ..timing.compute_writes(indices[4].expect("active AO timestamp"))
                        });
                screen.encode(encoder, writes);
            }
        }
        Ok(Some(plan.graph()))
    }

    pub(super) fn draw_materials(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        geometry: &FrameGeometry<'_>,
        draws: &[Draw],
        stage: MaterialPass<'_>,
        submission: Option<&mut IndexedShadeSubmission>,
    ) {
        match geometry {
            FrameGeometry::Stream(geometry) => self.materials.draw(pass, geometry, draws, stage),
            FrameGeometry::Indexed(geometry) => {
                self.indexed.draw(pass, geometry, draws, stage, submission);
            }
        }
    }
}
