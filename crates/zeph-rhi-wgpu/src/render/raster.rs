use anyhow::Result;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, Extent, Frame, IndexedTransparency, RasterPlan,
    STANDARD_TERRAIN_SHADER, TEXTURE_SET, TextureHandle, TextureSampler, VisibilityView,
};

use crate::{
    ascii::AsciiResolve, attachments, fxaa::Fxaa, gpu_errors, texture::Textures,
    visibility::VisibilityRaster,
};

use super::{
    Pipelines, RenderDevice,
    pipelines::{
        VERTEX_ATTRIBUTES, create_material_pipeline, create_particle_pipeline, create_pipeline,
        vertex_layout,
    },
};

impl RenderDevice {
    pub(crate) fn prepare_temporal_visibility(
        &mut self,
        extent: Extent,
        frame: Frame<'_>,
        visualize_motion: bool,
    ) -> Result<Option<IndexedTransparency>> {
        let has_blend_ranges = !visualize_motion
            && frame
                .draws
                .iter()
                .any(|draw| draw.alpha == AlphaMode::Blend);
        let mode = if has_blend_ranges && self.weighted_temporal_ldr_supported {
            frame.visibility.unwrap().transparency()
        } else {
            IndexedTransparency::Sorted
        };
        let gpu = self.uses_visibility_compute(frame);
        self.visibility.prepare(
            &self.device,
            &self.queue,
            frame,
            VisibilityRaster {
                target: (self.color_format, 1),
                mode: (!visualize_motion).then_some(mode),
                temporal: true,
                shadow_receiver: false,
                local_shadow_update: Default::default(),
            },
            &mut self.textures,
            gpu,
        )?;
        if visualize_motion {
            return Ok(None);
        }
        self.weighted.prepare(
            &self.device,
            extent,
            self.color_format,
            1,
            mode == IndexedTransparency::Weighted && self.has_temporal_indexed_blends(),
        )?;
        Ok(has_blend_ranges.then_some(mode))
    }

    pub(crate) fn has_temporal_indexed_blends(&self) -> bool {
        self.visibility.has_indexed_blends()
    }

    pub(crate) fn temporal_weighted_opaque(&self) -> Option<&wgpu::TextureView> {
        self.weighted.targets().map(|targets| targets.opaque_view())
    }

    pub(crate) fn write_temporal_indexed_blend_view(
        &self,
        frame: Frame<'_>,
        jitter_ndc: [f32; 2],
    ) -> Result<()> {
        let view = frame.visibility.unwrap().view;
        let mut clip = *view.clip_from_world();
        for column in &mut clip {
            column[0] += jitter_ndc[0] * column[3];
            column[1] += jitter_ndc[1] * column[3];
        }
        self.visibility
            .write_blend_view(&self.queue, VisibilityView::with_eye(clip, *view.eye())?);
        Ok(())
    }

    pub(crate) fn draw_temporal_indexed_blend(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: Frame<'_>,
    ) {
        self.visibility
            .draw_blend(pass, frame, &self.textures, IndexedTransparency::Sorted);
    }

    pub(crate) fn encode_weighted_accumulation(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        frame: Frame<'_>,
        preserve_depth: bool,
    ) {
        self.weighted
            .targets()
            .unwrap()
            .accumulate(encoder, depth, preserve_depth, |pass| {
                self.visibility.draw_blend(
                    pass,
                    frame,
                    &self.textures,
                    IndexedTransparency::Weighted,
                )
            });
    }

    pub(super) fn prepare_raster_draws(&mut self, frame: Frame<'_>) -> Result<()> {
        self.prepare_material_buffers(frame)?;
        let samples = attachments::sample_count(self.anti_aliasing);
        if !frame.project_surfaces.is_empty() {
            self.project_surfaces.prepare(
                &self.device,
                self.textures.layout(),
                self.color_format,
                samples,
                frame,
            )?;
        }
        if frame.terrain.is_some() && self.pipelines.terrain.is_none() {
            let terrain = self
                .terrain
                .as_ref()
                .expect("prepared wgpu terrain bindings");
            self.pipelines.terrain = Some(gpu_errors(
                &self.device,
                "creating Standard terrain pipeline",
                || {
                    let layout =
                        self.device
                            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                                label: Some("Standard terrain layout"),
                                bind_group_layouts: &[Some(&terrain.layout)],
                                immediate_size: 0,
                            });
                    create_pipeline(
                        &self.device,
                        self.color_format,
                        STANDARD_TERRAIN_SHADER,
                        ("vs_material", "fs_standard_terrain"),
                        Some(&layout),
                        &[vertex_layout(&VERTEX_ATTRIBUTES)],
                        (Some(samples), false, None),
                    )
                },
            )?);
        }
        for draw in frame.stream_draws() {
            if let Some((texture, sampler)) = draw.custom_sprite_sampling() {
                self.textures.prepare(&self.device, texture, sampler)?;
            }
            let maps = match draw.raster_texture() {
                None if draw.is_particle() && self.pipelines.particle.is_none() => {
                    self.pipelines.particle = Some(gpu_errors(
                        &self.device,
                        "creating wgpu particle pipeline",
                        || create_particle_pipeline(&self.device, self.color_format, samples),
                    )?);
                    continue;
                }
                Some(DrawTexture::Sprite(_))
                    if draw.alpha == AlphaMode::Blend
                        && self.pipelines.blended_sprite.is_none() =>
                {
                    self.pipelines.blended_sprite = Some(gpu_errors(
                        &self.device,
                        "creating wgpu blended sprite pipeline",
                        || {
                            self.pipelines.create_blended_sprite(
                                &self.device,
                                self.color_format,
                                Some(samples),
                            )
                        },
                    )?);
                    continue;
                }
                Some(
                    texture @ (DrawTexture::Material { .. } | DrawTexture::DetailedMaterial { .. }),
                ) => MaterialMaps::new(texture),
                _ => continue,
            };
            let detailed = maps.is_detailed();
            let separate_uvs = draw.has_separate_uvs();
            let alpha = draw.alpha.for_samples(samples);
            let slot = self.pipelines.material_slot(detailed, separate_uvs, alpha);
            if slot.is_none() {
                let texture_layout = self.textures.layout().clone();
                let detail_layout = if detailed {
                    Some(self.textures.detail_layout(&self.device)?)
                } else {
                    None
                };
                *slot = Some(gpu_errors(
                    &self.device,
                    "creating wgpu material pipeline",
                    || {
                        create_material_pipeline(
                            &self.device,
                            self.color_format,
                            &texture_layout,
                            detail_layout,
                            samples,
                            alpha,
                            separate_uvs,
                        )
                    },
                )?);
            }
            maps.prepare(&self.device, &mut self.textures)?;
        }
        Ok(())
    }

    pub(super) fn encode_raster_draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: Frame<'_>,
        plan: &RasterPlan,
    ) {
        zeph_profile::scope!("wgpu encode draw pass");
        let gpu_visibility = self.uses_visibility_compute(frame);
        let weighted = self.weighted.targets();
        let overlays = plan.has_overlay();
        let fxaa = self.fxaa.as_ref();
        let scene_output = fxaa.map_or(output, Fxaa::source);
        let timing = self.timing.as_ref();
        let [r, g, b, a] = frame.clear.map(f64::from);
        let clear = wgpu::Color { r, g, b, a };
        let index = u32::from(gpu_visibility);
        let mut color = weighted.map_or_else(
            || {
                attachments::color_attachment(
                    scene_output,
                    self.raster_multisampled_color(plan),
                    clear,
                )
            },
            |targets| targets.opaque_attachment(clear),
        );
        if plan.resolves_after_overlay() {
            color.resolve_target = None;
            color.ops.store = wgpu::StoreOp::Store;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Showcase pass"),
            color_attachments: &[Some(color)],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: if weighted.is_some()
                        || (overlays && frame.visibility.is_none() && plan.ascii_cells().is_none())
                        || plan.ascii_depth().is_some()
                    {
                        wgpu::StoreOp::Store
                    } else {
                        wgpu::StoreOp::Discard
                    },
                }),
                stencil_ops: None,
            }),
            timestamp_writes: timing.and_then(|timing| {
                let ends_interval = weighted.is_none()
                    && fxaa.is_none()
                    && (!overlays || plan.ascii_cells().is_some());
                match (frame.radiance_2d.is_some(), ends_interval) {
                    (false, true) => Some(timing.pass_writes(index)),
                    (false, false) => Some(timing.pass_start(index)),
                    (true, true) => Some(timing.pass_end(index)),
                    (true, false) => None,
                }
            }),
            ..Default::default()
        });
        let indexed = frame.visibility.is_some();
        let draws = frame.stream_draws();
        self.draw_stream(
            &mut pass,
            &self.pipelines,
            frame,
            &self.vertices,
            draws.iter().filter(|draw| {
                (!overlays || !draw.is_screen_overlay())
                    && (!indexed || !draw.is_standard_world_blend())
            }),
        );
        if indexed {
            self.visibility
                .draw_opaque(&mut pass, frame, &self.textures, gpu_visibility);
            if !draws.is_empty() {
                self.draw_stream(
                    &mut pass,
                    &self.pipelines,
                    frame,
                    &self.vertices,
                    draws.iter().filter(|draw| draw.is_standard_world_blend()),
                );
            }
            if weighted.is_none() && self.visibility.has_indexed_blends() {
                self.visibility.draw_blend(
                    &mut pass,
                    frame,
                    &self.textures,
                    IndexedTransparency::Sorted,
                );
            }
        }
    }

    fn raster_multisampled_color(&self, plan: &RasterPlan) -> Option<&wgpu::TextureView> {
        plan.multisampled_color().map(|_| {
            &self
                .multisampled_color
                .as_ref()
                .expect("prepared multisample color")
                .1
        })
    }

    pub(super) fn encode_raster_weighted_resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        frame: Frame<'_>,
    ) {
        let fxaa = self.fxaa.as_ref();
        let timing = self
            .timing
            .as_ref()
            .filter(|_| fxaa.is_none())
            .map(|timing| timing.pass_end(u32::from(self.uses_visibility_compute(frame))));
        self.weighted
            .targets()
            .expect("prepared weighted targets")
            .resolve(encoder, fxaa.map_or(output, Fxaa::source), timing);
    }

    pub(super) fn encode_raster_fxaa(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        frame: Frame<'_>,
        overlays: bool,
    ) {
        let index = u32::from(self.uses_visibility_compute(frame));
        drop(
            self.fxaa.as_ref().expect("prepared FXAA filter").encode(
                encoder,
                output,
                false,
                self.timing
                    .as_ref()
                    .filter(|_| !overlays)
                    .map(|timing| timing.pass_end(index)),
            ),
        );
    }

    pub(super) fn encode_raster_overlays(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: Frame<'_>,
        plan: &RasterPlan,
    ) {
        let index = u32::from(self.uses_visibility_compute(frame));
        let mut color = attachments::color_attachment(
            output,
            self.raster_multisampled_color(plan),
            wgpu::Color::TRANSPARENT,
        );
        color.ops.load = wgpu::LoadOp::Load;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Screen overlay"),
            color_attachments: &[Some(color)],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: if frame.visibility.is_some() {
                        wgpu::LoadOp::Clear(0.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: self.timing.as_ref().map(|timing| timing.pass_end(index)),
            ..Default::default()
        });
        self.draw_stream(
            &mut pass,
            &self.pipelines,
            frame,
            &self.vertices,
            frame
                .stream_draws()
                .iter()
                .filter(|draw| draw.is_screen_overlay()),
        );
    }

    pub(super) fn encode_ascii_raster_overlays(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        resolve: AsciiResolve<'_>,
        frame: Frame<'_>,
    ) {
        let pipelines = resolve
            .raster_overlay
            .expect("prepared ASCII overlay pipelines");
        let mut pass = resolve.begin_overlay(encoder);
        self.draw_stream(
            &mut pass,
            pipelines,
            frame,
            &self.vertices,
            frame
                .stream_draws()
                .iter()
                .filter(|draw| draw.is_screen_overlay()),
        );
    }

    pub(crate) fn draw_temporal_hud(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &Pipelines,
        frame: Frame<'_>,
        vertices: &wgpu::Buffer,
    ) {
        self.draw_stream(
            pass,
            pipelines,
            frame,
            vertices,
            frame
                .stream_draws()
                .iter()
                .filter(|draw| draw.is_screen_overlay()),
        );
    }

    fn draw_stream<'a>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &Pipelines,
        frame: Frame<'_>,
        vertices: &wgpu::Buffer,
        draws: impl Iterator<Item = &'a Draw>,
    ) {
        let mut draws = draws.peekable();
        if draws.peek().is_none() {
            return;
        }
        pass.set_vertex_buffer(0, vertices.slice(..));
        let material_uvs = (!frame.material_uvs.is_empty()).then(|| self.material_uv_buffer());
        if material_uvs.is_none() && !frame.material_details.is_empty() {
            pass.set_vertex_buffer(1, self.detail_buffer().slice(..));
        }
        let samples = attachments::sample_count(self.anti_aliasing);
        for draw in draws {
            let mut first_vertex = draw.first_vertex;
            let end_vertex = first_vertex + draw.vertex_count;
            if first_vertex == 0
                && !draw.is_screen_overlay()
                && let Some(paint) = frame.terrain
            {
                pass.set_pipeline(
                    pipelines
                        .terrain
                        .as_ref()
                        .expect("prepared Standard terrain pipeline"),
                );
                pass.set_bind_group(0, self.terrain.as_ref().unwrap().group(), &[]);
                pass.draw(0..paint.vertices, 0..1);
                first_vertex = paint.vertices;
                if first_vertex == end_vertex {
                    continue;
                }
            }
            let texture = draw.raster_texture();
            let alpha = draw.alpha.for_samples(samples);
            if let Some(surface) = frame.project_surface(*draw) {
                let kind = zeph_rhi::project_surface::SurfaceKind::from_draw(*draw)
                    .expect("validated project surface draw");
                let sampled = match texture {
                    Some(DrawTexture::Sprite(handle)) => {
                        Some(self.draw_texture(handle, draw.sprite_sampler()))
                    }
                    Some(DrawTexture::Material {
                        base_color,
                        samplers: [sampler, _],
                        ..
                    })
                    | Some(DrawTexture::DetailedMaterial {
                        base_color,
                        samplers: [sampler, ..],
                        ..
                    }) => Some(self.draw_texture(base_color, sampler)),
                    _ => None,
                };
                self.project_surfaces.bind(
                    pass,
                    self.color_format,
                    samples,
                    surface,
                    kind,
                    sampled,
                );
                pass.draw(first_vertex..end_vertex, 0..1);
                continue;
            }
            if let Some(uvs) = material_uvs {
                let has_details = alpha.is_masked()
                    || matches!(texture, Some(DrawTexture::DetailedMaterial { .. }));
                if has_details {
                    pass.set_vertex_buffer(1, self.detail_buffer().slice(..));
                }
                if draw.has_separate_uvs() {
                    pass.set_vertex_buffer(1 + u32::from(has_details), uvs.slice(..));
                }
            }
            match texture {
                None if draw.is_particle() => pass.set_pipeline(
                    pipelines
                        .particle
                        .as_ref()
                        .expect("prepared wgpu particle pipeline"),
                ),
                None => pass.set_pipeline(&pipelines.colored),
                Some(
                    DrawTexture::WorldGuide
                    | DrawTexture::WorldSprite(_)
                    | DrawTexture::WorldCutoutSprite(_)
                    | DrawTexture::WorldAtlasSprite(_)
                    | DrawTexture::SolidMaterial { .. },
                ) => {
                    unreachable!("HDR world draws require HDR lighting")
                }
                Some(
                    DrawTexture::ScreenOverlay(_)
                    | DrawTexture::FilteredScreenOverlay(_)
                    | DrawTexture::AtlasSprite(_),
                ) => {
                    unreachable!("normalized raster texture")
                }
                Some(DrawTexture::Sprite(texture)) => {
                    if frame.radiance_2d.is_some() && !draw.is_screen_overlay() {
                        let radiance = self
                            .radiance_2d
                            .as_ref()
                            .expect("prepared wgpu 2D radiance sprite pipeline");
                        pass.set_pipeline(&radiance.sprite);
                        pass.set_bind_group(1, radiance.sprite_group(), &[]);
                    } else {
                        pass.set_pipeline(if alpha == AlphaMode::Blend {
                            pipelines
                                .blended_sprite
                                .as_ref()
                                .expect("prepared wgpu blended sprite pipeline")
                        } else {
                            &pipelines.textured
                        });
                    }
                    pass.set_bind_group(
                        TEXTURE_SET,
                        self.draw_texture(texture, draw.sprite_sampler()),
                        &[],
                    );
                }
                Some(
                    texture @ (DrawTexture::Material { .. } | DrawTexture::DetailedMaterial { .. }),
                ) => {
                    let maps = MaterialMaps::new(texture);
                    pass.set_pipeline(pipelines.material(
                        maps.is_detailed(),
                        draw.has_separate_uvs(),
                        alpha,
                    ));
                    maps.bind(pass, &self.textures);
                }
            }
            pass.draw(first_vertex..end_vertex, 0..1);
        }
    }

    fn draw_texture(&self, handle: TextureHandle, sampler: TextureSampler) -> &wgpu::BindGroup {
        self.textures
            .get_sampled(handle, sampler)
            .expect("prepared wgpu texture bindings")
    }
}

pub(crate) struct MaterialMaps {
    surface: [(TextureHandle, TextureSampler); 2],
    details: Option<([TextureHandle; 3], [TextureSampler; 3])>,
}

impl MaterialMaps {
    pub(crate) fn new(texture: DrawTexture) -> Self {
        let (base, metal, samplers, details) = match texture {
            DrawTexture::Material {
                base_color,
                metallic_roughness,
                samplers,
                ..
            } => (base_color, metallic_roughness, samplers, None),
            DrawTexture::DetailedMaterial {
                base_color,
                metallic_roughness,
                normal,
                occlusion,
                emissive,
                samplers: [base, metal, detail_samplers @ ..],
                ..
            } => (
                base_color,
                metallic_roughness,
                [base, metal],
                Some(([normal, occlusion, emissive], detail_samplers)),
            ),
            _ => unreachable!("material texture"),
        };
        Self {
            surface: [(base, samplers[0]), (metal, samplers[1])],
            details,
        }
    }

    pub(crate) fn is_detailed(&self) -> bool {
        self.details.is_some()
    }

    pub(crate) fn prepare(&self, device: &wgpu::Device, textures: &mut Textures) -> Result<()> {
        for (handle, sampler) in self.surface {
            textures.prepare(device, handle, sampler)?;
        }
        if let Some(bindings) = self.details {
            textures.detail_layout(device)?;
            textures.prepare_detail(device, bindings)?;
        }
        Ok(())
    }

    pub(crate) fn bind(&self, pass: &mut wgpu::RenderPass<'_>, textures: &Textures) {
        for (index, (handle, sampler)) in self.surface.into_iter().enumerate() {
            pass.set_bind_group(
                index as u32,
                textures
                    .get_sampled(handle, sampler)
                    .expect("prepared wgpu texture bindings"),
                &[],
            );
        }
        if let Some(bindings) = self.details {
            pass.set_bind_group(2, textures.detail(bindings), &[]);
        }
    }
}
