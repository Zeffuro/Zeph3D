use std::time::Duration;

use anyhow::{Result, ensure};
use zeph_asset::AssetId;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, Extent, MAX_VERTICES, TextureHandle, UI_TEXT_EFFECT,
    VisibilityFrame, VisibilityView,
};
use zeph_scene::Visual;

use crate::{
    Project, geometry::QUAD_VERTICES, materials::View, picking::ViewportProjection,
    terrain::TerrainMesh,
};

use super::{SceneFrame, SurfaceKind, append, append_ordered_ui, entity_sprite_texture};
use crate::presenter::{
    MotionHistory, SceneRenderer, authored_indexed::SkinInput, gameplay_draw, skinning,
};

impl SceneRenderer {
    pub(in crate::presenter) fn frame_authored_indexed(
        &mut self,
        project: &Project,
        extent: Extent,
        camera: View,
        elapsed: Duration,
        motion: Option<&mut MotionHistory>,
    ) -> Result<SceneFrame<'_>> {
        let scene = &project.scenes[self.scene];
        let terrain_count = self
            .terrain
            .as_ref()
            .map_or(0, TerrainMesh::lighting_vertex_count);
        let mixed_avatar = self.avatar.is_some();
        if mixed_avatar {
            self.append_indexed_avatar(project, extent, camera, terrain_count, motion)?;
        }
        let batch = self
            .authored_indexed
            .as_mut()
            .expect("prepared indexed entities");
        let runtime = self.runtime.as_ref().expect("indexed entity runtime");
        let skin_input = batch.has_skins().then(|| SkinInput {
            sampler: &mut self.entity_skins,
            sampled_seconds: runtime.with_render_world(|world| world.sample_seconds()),
            cursor_seconds: elapsed.as_secs_f64(),
            character: self.character.as_deref(),
        });
        let moved = batch.sample_indexed_motion(runtime, elapsed, skin_input)?;
        let mut frame = if let Some(lighting) = &mut self.lighting {
            if moved || mixed_avatar {
                lighting.set_mixed_indexed_caster_bounds(batch.caster_bounds(), terrain_count);
            }
            lighting.update_attached_lights(runtime);
            lighting.refresh_indexed_radiance(
                project,
                &batch.mesh,
                &batch.instances,
                (&batch.materials, &batch.ranges),
            )?;
            SceneFrame::from_lighting(scene, lighting, camera, elapsed, &mut self.draws)
        } else {
            if let Some(terrain) = &mut self.terrain {
                ensure!(
                    terrain_count <= MAX_VERTICES,
                    "indexed terrain exceeds the vertex submission limit"
                );
                terrain.append(camera, &mut self.vertices);
            }
            SceneFrame::new(scene, elapsed, &mut self.draws)
        };
        let projection = ViewportProjection::new(extent, camera.clip);
        if self.terrain.is_some() {
            self.terrain_pick = Some((projection, 0..terrain_count));
        }
        if let Some(authored) = &mut self.authored_geometry {
            authored.view = Some(projection);
            authored.hdr_view = Some(camera);
            if !self.surfaces.sprites.is_empty() {
                runtime.with_render_world(|world| -> Result<()> {
                    for instance in world.instances() {
                        if let Visual::Sprite(slot) = instance.visual {
                            let start = self.vertices.len();
                            self.surfaces.append_sprite(
                                slot as usize,
                                instance,
                                camera,
                                runtime,
                                &mut self.vertices,
                            )?;
                            authored.append_hdr(instance.entity, 0..0, start..self.vertices.len());
                        }
                    }
                    Ok(())
                })?;
            }
        }
        let outline_start = self.vertices.len();
        frame.textured_start = outline_start as u32;
        if let Some(ui) = &mut self.runtime_ui {
            gameplay_draw::update_hud(
                ui,
                scene,
                self.character.as_deref(),
                None,
                None,
                Some(runtime),
            )?;
            frame.screen_overlay_start = Some(self.vertices.len() as u32);
            frame.textured_start = ui.append_overlay(extent, &mut self.vertices)? as u32;
            frame.screen_images = ui.image_draws();
            frame.font_blend = scene.uses_shaped_ui_font();
            frame.font_effects = ui.has_text_effects();
        }
        if self.surfaces.has_outlines() {
            let mut ranges = Vec::new();
            let added = runtime.with_render_world(|world| {
                self.surfaces.insert_outlines(
                    project,
                    (runtime, world.instances()),
                    (camera, extent),
                    Some(scene.source_mesh_coordinates),
                    (&mut self.vertices, &mut ranges, outline_start),
                    |instance, outline, vertices| {
                        skinning::outline::append(
                            &mut self.entity_skins,
                            instance,
                            (
                                world.sample_seconds(),
                                elapsed.as_secs_f64(),
                                self.character.as_deref(),
                            ),
                            (camera, extent),
                            outline,
                            vertices,
                        )
                    },
                )
            })? as u32;
            self.surfaces.frame.ranges.extend(ranges);
            frame.textured_start += added;
            if let Some(start) = &mut frame.screen_overlay_start {
                *start += added;
            }
        }
        frame.entity_sprites = &self.surfaces.sprites;
        frame.indexed_sprite_ranges = &self.surfaces.frame.ranges;
        if !self.vertices.is_empty() {
            ensure!(
                self.vertices.len() <= MAX_VERTICES,
                "indexed scene exceeds the streamed vertex submission limit"
            );
            frame.vertices = &self.vertices;
            frame.indexed_stream_draws = Some(&mut self.indexed_stream_draws);
        }
        let view = VisibilityView::with_eye(
            camera.clip.to_cols_array_2d(),
            camera
                .eye
                .extend(if camera.orthographic { 0.0 } else { 1.0 })
                .to_array(),
        )?;
        frame.materials = &batch.materials;
        frame.terrain = self.terrain.as_ref().and_then(TerrainMesh::surface);
        frame.surface_ranges = &batch.ranges;
        frame.visibility = Some(
            VisibilityFrame::with_mesh(view, &batch.mesh, &batch.instances)
                .with_deforming_geometry(batch.has_deforming_geometry()),
        );
        Ok(frame)
    }
}

impl SceneFrame<'_> {
    pub(super) fn prepare_indexed_stream(
        &self,
        draws: &mut Vec<Draw>,
        font: Option<TextureHandle>,
        white: Option<TextureHandle>,
        image: impl Fn(&AssetId) -> Result<TextureHandle>,
    ) -> Result<()> {
        draws.clear();
        let hdr = self.lighting.is_some();
        if !hdr {
            let terrain_end = self.indexed_sprite_ranges.first().map_or_else(
                || self.screen_overlay_start.unwrap_or(self.textured_start),
                |range| range.start,
            );
            append(draws, 0, terrain_end, None, AlphaMode::Opaque);
        }
        for range in self.indexed_sprite_ranges {
            let texture = match range.kind {
                SurfaceKind::EntitySprite(index) => Some(entity_sprite_texture(
                    &self.entity_sprites[index],
                    hdr,
                    &image,
                )?),
                SurfaceKind::MeshOutline => super::mesh_outline_texture(hdr, white)?,
                _ => unreachable!("invalid indexed streamed surface"),
            };
            append(draws, range.start, range.end, texture, AlphaMode::Opaque);
        }
        let Some(overlay_start) = self.screen_overlay_start else {
            return Ok(());
        };
        let image_count = self.screen_images.map_or(0, |images| images.len());
        let end = self.vertices.len() - image_count * QUAD_VERTICES;
        let glyphs = &self.vertices[self.textured_start as usize..end];
        ensure!(
            font.is_some() || glyphs.is_empty(),
            "scene texture was not uploaded"
        );
        let font_alpha = if self.font_blend {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        };
        let blended = (!glyphs.is_empty() && self.font_blend)
            || (self.font_effects
                && glyphs
                    .as_chunks::<QUAD_VERTICES>()
                    .0
                    .iter()
                    .any(|glyph| glyph[0].view_metallic[3] == UI_TEXT_EFFECT))
            || self.screen_images.is_some_and(|images| images.blended);
        if self.lighting.is_some() || blended {
            return append_ordered_ui(
                draws,
                self.vertices,
                overlay_start,
                self.textured_start,
                (font, font_alpha),
                self.screen_images,
                image,
            );
        }
        append(
            draws,
            overlay_start,
            self.textured_start,
            Some(DrawTexture::ScreenOverlay(None)),
            AlphaMode::Opaque,
        );
        append(
            draws,
            self.textured_start,
            end as u32,
            Some(DrawTexture::ScreenOverlay(font)),
            AlphaMode::Opaque,
        );
        if let Some(images) = self.screen_images {
            for index in 0..image_count {
                let start = (end + index * QUAD_VERTICES) as u32;
                let texture = DrawTexture::ScreenOverlay(Some(image(images.texture(index))?));
                append(
                    draws,
                    start,
                    start + QUAD_VERTICES as u32,
                    Some(texture),
                    AlphaMode::Opaque,
                );
            }
        }
        Ok(())
    }
}
