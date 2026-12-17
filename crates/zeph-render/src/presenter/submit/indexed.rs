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
    MotionHistory, SceneRenderer, authored_indexed::SkinInput, camera_body, gameplay_draw,
    motion::source_id, skinning,
};

impl SceneRenderer {
    pub(in crate::presenter) fn frame_authored_indexed(
        &mut self,
        project: &Project,
        extent: Extent,
        camera: View,
        elapsed: Duration,
        mut motion: Option<&mut MotionHistory>,
        hide_first_person_body: bool,
    ) -> Result<SceneFrame<'_>> {
        let scene = &project.scenes[self.scene];
        let terrain_count = self
            .terrain
            .as_ref()
            .map_or(0, TerrainMesh::lighting_vertex_count);
        let mixed_avatar = self.avatar.is_some();
        if mixed_avatar {
            self.append_indexed_avatar(
                project,
                extent,
                camera,
                terrain_count,
                motion.as_deref_mut(),
            )?;
        }
        let batch = self
            .authored_indexed
            .as_mut()
            .expect("prepared indexed entities");
        let body = self.first_person_body.as_ref();
        let hidden = body.filter(|_| hide_first_person_body);
        let runtime = self.runtime.as_mut().expect("indexed entity runtime");
        let sampled_seconds = runtime.with_render_world(|world| world.sample_seconds());
        let skin_input = batch.has_skins().then_some(SkinInput {
            sampler: &mut self.entity_skins,
            sampled_seconds,
            cursor_seconds: elapsed.as_secs_f64(),
            character: self.character.as_deref(),
        });
        let moved = batch.sample_indexed_motion(runtime, elapsed, skin_input, body, hidden)?;
        let prefabs_moved = batch.sample_indexed_prefabs(&self.prefab_instances, runtime)?;
        let skinned_prefabs_moved = if batch.has_skinned_prefabs() {
            batch.sample_skinned_prefabs(
                &self.prefab_instances,
                runtime,
                &self.surfaces.materials,
                SkinInput {
                    sampler: &mut self.entity_skins,
                    sampled_seconds,
                    cursor_seconds: elapsed.as_secs_f64(),
                    character: self.character.as_deref(),
                },
            )?
        } else {
            false
        };
        let eye = camera
            .eye
            .extend(if camera.orthographic { 0.0 } else { 1.0 })
            .to_array();
        let (mesh, materials, ranges) = batch.draw_data();
        let has_mesh = mesh.index_count() != 0;
        let mut frame = if let Some(lighting) = &mut self.lighting {
            if moved || prefabs_moved || skinned_prefabs_moved || mixed_avatar {
                lighting.set_mixed_indexed_caster_bounds(batch.caster_bounds(), terrain_count);
            }
            lighting.update_attached_lights(runtime);
            lighting.refresh_indexed_radiance(
                project,
                mesh,
                batch.resident_instances(),
                (materials, ranges),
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
        let mut motion = motion.filter(|_| has_mesh && frame.lighting.is_none());
        if let Some(history) = motion.as_deref_mut() {
            history.begin_view(
                extent,
                camera,
                source_id(&self.motion_source),
                source_id(&project.motion_source),
            );
            history.record_indexed_terrain(&self.vertices[..terrain_count]);
        }
        if let Some(authored) = &mut self.authored_geometry {
            authored.view = Some(projection);
            authored.hdr_view = Some(camera);
            if !self.surfaces.sprites.is_empty() {
                runtime.with_render_world(|world| -> Result<()> {
                    for instance in camera_body::visible(world.instances(), hidden) {
                        if let Visual::Sprite(slot) = instance.visual {
                            let start = self.vertices.len();
                            let range = self.surfaces.draw_sprite(
                                slot as usize,
                                instance,
                                camera,
                                runtime,
                                &mut self.vertices,
                            )?;
                            if let Some(history) = motion.as_deref_mut() {
                                let SurfaceKind::EntitySprite(slot) = range.kind else {
                                    unreachable!("entity sprite quad uses its resolved slot");
                                };
                                let appearance = self.surfaces.sprites[slot]
                                    .as_ref()
                                    .expect("resolved entity sprite appearance");
                                let quad = self.vertices[start..]
                                    .try_into()
                                    .expect("entity sprite emits one quad");
                                history.record_indexed_sprite(
                                    instance.entity,
                                    appearance.current_texture(),
                                    start,
                                    quad,
                                );
                            }
                            self.surfaces.frame.ranges.push(range);
                            authored.append_hdr(instance, 0..0, start..self.vertices.len());
                        }
                    }
                    Ok(())
                })?;
            }
        }
        let outline_start = self.vertices.len();
        if self.surfaces.has_outlines() {
            let mut ranges = Vec::new();
            runtime.with_render_world(|world| {
                self.surfaces.insert_outlines(
                    project,
                    (runtime, camera_body::visible(world.instances(), hidden)),
                    (camera, extent),
                    Some((scene.source_mesh_coordinates, motion.as_deref_mut())),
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
            })?;
            self.surfaces.frame.ranges.extend(ranges);
        }
        if let Some(decals) = &mut self.decals {
            let surfaces = &mut self.surfaces.frame;
            decals.update_indexed(runtime, batch, self.terrain.as_ref(), eye);
            decals.append(
                camera,
                frame.lighting.is_some(),
                (
                    &mut self.vertices,
                    &mut surfaces.ranges,
                    &mut surfaces.blend_order,
                ),
            );
            surfaces
                .blend_order
                .sort_unstable_by(|(left, near), (right, far)| {
                    far.total_cmp(near).then_with(|| left.cmp(right))
                });
            frame.decal_textures = decals.textures();
        }
        if self.movement_trails {
            let surfaces = &mut self.surfaces.frame;
            frame.movement_trail_draws = super::super::trails::append(
                runtime,
                camera,
                frame.lighting.is_some(),
                (
                    &mut self.vertices,
                    &mut surfaces.ranges,
                    &mut surfaces.blend_order,
                ),
            );
            if frame.movement_trail_draws {
                surfaces
                    .blend_order
                    .sort_unstable_by(|(left, near), (right, far)| {
                        far.total_cmp(near).then_with(|| left.cmp(right))
                    });
            }
        }
        if let Some(decals) = &mut self.material_decals {
            decals.update(runtime, camera.clip, extent);
            frame.material_decals = Some(decals);
        }
        ensure!(
            self.vertices.len() <= MAX_VERTICES,
            "indexed scene exceeds the streamed vertex submission limit"
        );
        frame.textured_start = self.vertices.len() as u32;
        let show_ui = self.authored_ui_hidden != Some(true);
        if let Some(ui) = self.runtime_ui.as_mut().filter(|_| show_ui) {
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
        frame.entity_sprites = &self.surfaces.sprites;
        frame.indexed_sprite_ranges = &self.surfaces.frame.ranges;
        if let Some(history) = motion {
            history.record_unpaired_until(&self.vertices);
        }
        if !self.vertices.is_empty() {
            frame.vertices = &self.vertices;
            if has_mesh {
                frame.indexed_stream_draws = Some(&mut self.indexed_stream_draws);
            }
        }
        let view = VisibilityView::with_eye(camera.clip.to_cols_array_2d(), eye)?;
        frame.materials = materials;
        frame.terrain = self.terrain.as_ref().and_then(TerrainMesh::surface);
        frame.blend_order = &self.surfaces.frame.blend_order;
        frame.surface_ranges = if has_mesh {
            ranges
        } else {
            frame.indexed_sprite_ranges
        };
        frame.visibility = has_mesh.then(|| {
            let visibility = VisibilityFrame::with_mesh(view, mesh, batch.resident_instances())
                .with_deforming_geometry(batch.has_deforming_geometry())
                .with_script_bases(batch.may_use_script_bases());
            if scene.occlusion_culling {
                batch.occlude(visibility, extent, &mut self.camera_occlusion);
                visibility.with_camera_occlusion(&self.camera_occlusion)
            } else {
                visibility
            }
        });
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
                    self.entity_sprites,
                    index,
                    hdr,
                    &image,
                )?),
                SurfaceKind::MeshOutline => super::mesh_outline_texture(hdr, white)?,
                SurfaceKind::Decal(_) | SurfaceKind::Trail => continue,
                _ => unreachable!("invalid indexed streamed surface"),
            };
            append(draws, range.start, range.end, texture, AlphaMode::Opaque);
        }
        let world_sprite = if hdr {
            DrawTexture::WorldSprite
        } else {
            DrawTexture::Sprite
        };
        for &(range, _) in self.blend_order {
            let range = &self.indexed_sprite_ranges[range];
            let texture = match range.kind {
                SurfaceKind::Decal(index) => image(&self.decal_textures[index])?,
                SurfaceKind::Trail => white.ok_or_else(|| {
                    anyhow::anyhow!("the white texture for movement trails was not uploaded")
                })?,
                _ => unreachable!("invalid indexed blended surface"),
            };
            append(
                draws,
                range.start,
                range.end,
                Some(world_sprite(texture)),
                AlphaMode::Blend,
            );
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
