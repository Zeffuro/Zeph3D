use std::time::Duration;

use anyhow::{Context, Result, ensure};
use zeph_rhi::{Extent, MAX_LIGHTING_VERTICES, MAX_VERTICES};
use zeph_scene::Visual;

use crate::{Project, geometry, materials::View, picking::ViewportProjection};

use super::{
    MotionHistory, MotionSource, SceneFrame, SceneRenderer, camera_body, gameplay_draw, skinning,
    source_id,
};

impl SceneRenderer {
    pub(super) fn frame_entity_hdr(
        &mut self,
        project: &Project,
        extent: Extent,
        camera: View,
        elapsed: Duration,
        mut motion: Option<&mut MotionHistory>,
        hide_first_person_body: bool,
    ) -> Result<SceneFrame<'_>> {
        let hidden = self
            .first_person_body
            .as_ref()
            .filter(|_| hide_first_person_body);
        let scene = &project.scenes[self.scene];
        let character = self.character.as_deref();
        let navigation = self.navigation.as_deref();
        let duel = self.duel.as_deref();
        let board_view = self.board_view.as_deref();
        let meshes = self
            .hdr_meshes
            .as_mut()
            .context("missing entity HDR mesh staging")?;
        let lighting = self.lighting.as_mut().context("missing entity HDR frame")?;
        let runtime = self.runtime.as_mut().context("missing HDR entity world")?;
        let authored = self
            .authored_geometry
            .as_mut()
            .context("missing HDR entity IDs")?;
        let projection = ViewportProjection::new(extent, camera.clip);
        self.board_projection = navigation.is_some().then_some(projection);
        let flat = &mut lighting.vertices;
        let textured = &mut lighting.material_mesh;
        flat.clear();
        textured.clear();
        if let Some(history) = &mut motion {
            history.begin_hdr_view(
                extent,
                camera,
                source_id(&self.motion_source),
                source_id(&project.motion_source),
            );
        }
        let start = flat.len();
        if let Some(terrain) = &self.terrain {
            terrain.append_lighting(flat);
            if let Some(history) = &mut motion {
                history.record_hdr_terrain(flat);
            }
        }
        let terrain = start..flat.len();
        if let Some(decals) = &mut self.decals {
            decals.begin_skin_frame(runtime);
        }
        let time = runtime.with_render_world(|world| -> Result<(u64, f64)> {
            for instance in camera_body::visible(world.instances(), hidden) {
                let start = flat.len();
                let material_start = textured.vertices.len();
                let mut motion_visual = instance.visual;
                match instance.visual {
                    Visual::Cube => {
                        if let Some(colors) =
                            gameplay_draw::cube_colors(board_view, duel, instance.entity)
                        {
                            geometry::lit_cube_with_colors(instance.transform, colors, flat);
                        } else {
                            geometry::lit_cube(instance.transform, flat);
                        }
                        if let Some(history) = &mut motion {
                            history.hdr_corners().flat.extend(0..flat.len() - start);
                        }
                    }
                    Visual::Mesh(_) | Visual::MaterialMesh { .. } => {
                        let rendered = super::mesh_lod::select(
                            project,
                            *instance,
                            camera.clip,
                            extent,
                            &mut self.mesh_lod_samples,
                        );
                        motion_visual = rendered.visual;
                        meshes.append(
                            project,
                            &self.surfaces,
                            &rendered,
                            flat,
                            textured,
                            motion.as_deref_mut().map(MotionHistory::hdr_corners),
                        )?;
                    }
                    Visual::Skinned | Visual::SkinnedEntity(_) => {
                        let input = skinning::draw_input(
                            scene,
                            (
                                &mut self.skinning,
                                &mut self.entity_skins,
                                self.avatar.as_ref(),
                            ),
                            character,
                            instance,
                            world.sample_seconds(),
                            elapsed.as_secs_f64(),
                        )?;
                        input.draw.append_hdr(
                            input.asset,
                            input.sample,
                            input.model,
                            (flat, textured),
                            motion.as_deref_mut().map(MotionHistory::hdr_corners),
                        )?;
                        if let Some(decals) = &mut self.decals {
                            input.record_decals(&mut decals.streamed_skins, &textured.materials);
                        }
                    }
                    Visual::Sprite(_) => continue,
                    _ => anyhow::bail!("unsupported visual in entity HDR"),
                }
                ensure!(
                    textured.vertices.len() <= MAX_VERTICES
                        && flat.len() + textured.vertices.len() <= MAX_LIGHTING_VERTICES,
                    "entity HDR scene exceeds the vertex submission limit"
                );
                authored.append_hdr(
                    instance,
                    start..flat.len(),
                    material_start..textured.vertices.len(),
                );
                if let Some(decals) = &mut self.decals {
                    decals.record(zeph_scene::DrawInstance {
                        visual: motion_visual,
                        ..*instance
                    });
                }
                if let Some(history) = &mut motion {
                    history.record_hdr(
                        instance.entity,
                        MotionSource::from_visual(
                            motion_visual,
                            scene,
                            &textured.materials,
                            self.entity_skins
                                .motion_asset(instance.visual)
                                .or_else(|| self.avatar.as_ref().map(|avatar| &avatar.asset)),
                        ),
                        (start, material_start),
                        (flat, &textured.vertices),
                    );
                }
            }
            Ok((world.tick(), world.sample_seconds()))
        })?;
        if !terrain.is_empty() {
            self.terrain_pick = Some((projection, terrain));
        }
        authored.view = Some(projection);
        authored.hdr_view = Some(camera);
        lighting.update_attached_lights(runtime);
        lighting.prepare_mesh(camera);
        lighting.refresh_streamed_radiance(project)?;
        let mesh = &mut lighting.material_mesh;
        if !self.surfaces.sprites.is_empty() {
            runtime.with_render_world(|world| -> Result<()> {
                for instance in camera_body::visible(world.instances(), hidden) {
                    if let Visual::Sprite(slot) = instance.visual {
                        let range = self.surfaces.draw_sprite(
                            slot as usize,
                            instance,
                            camera,
                            runtime,
                            &mut mesh.vertices,
                        )?;
                        authored.append_hdr(
                            instance,
                            0..0,
                            range.start as usize..range.end as usize,
                        );
                        mesh.ranges.push(range);
                    }
                }
                Ok(())
            })?;
        }
        if let Some(decals) = &mut self.decals {
            decals.update(project, self.terrain.as_ref(), &mesh.materials);
            decals.append(
                camera,
                true,
                (&mut mesh.vertices, &mut mesh.ranges, &mut mesh.blend_order),
            );
            mesh.sort_transparency();
        }
        if let Some(particles) = &mut self.particles {
            particles.append_hdr((runtime, &self.entity_skins.events), time, camera, mesh);
        }
        let movement_trail_draws = self.movement_trails
            && super::trails::append(
                runtime,
                camera,
                true,
                (&mut mesh.vertices, &mut mesh.ranges, &mut mesh.blend_order),
            );
        if movement_trail_draws {
            mesh.sort_transparency();
        }
        let outline_start = mesh.vertices.len();
        gameplay_draw::append_guides(
            character,
            navigation,
            duel,
            || camera.clip,
            &mut mesh.vertices,
        );
        if self.surfaces.has_outlines() {
            runtime.with_render_world(|world| {
                self.surfaces.insert_outlines(
                    project,
                    (runtime, camera_body::visible(world.instances(), hidden)),
                    (camera, extent),
                    None,
                    (&mut mesh.vertices, &mut mesh.ranges, outline_start),
                    |instance, outline, vertices| {
                        skinning::outline::append(
                            &mut self.entity_skins,
                            instance,
                            (world.sample_seconds(), elapsed.as_secs_f64(), character),
                            (camera, extent),
                            outline,
                            vertices,
                        )
                    },
                )
            })?;
        }
        ensure!(
            mesh.vertices.len() <= MAX_VERTICES,
            "entity HDR scene exceeds the vertex submission limit"
        );
        let guide_end = mesh.vertices.len() as u32;
        let show_ui = self.authored_ui_hidden != Some(true);
        let textured_start = if let Some(ui) = self.runtime_ui.as_mut().filter(|_| show_ui) {
            gameplay_draw::update_hud(ui, scene, character, navigation, duel, Some(runtime))?;
            ui.append_overlay(extent, &mut mesh.vertices)?
        } else {
            mesh.vertices.len()
        };
        let mut frame =
            SceneFrame::from_lighting(scene, lighting, camera, elapsed, &mut self.draws);
        frame.movement_trail_draws = movement_trail_draws;
        frame.entity_sprites = &self.surfaces.sprites;
        frame.terrain = self
            .terrain
            .as_ref()
            .and_then(crate::terrain::TerrainMesh::surface);
        frame.decal_textures = self
            .decals
            .as_deref()
            .map_or(&[], super::DecalScene::textures);
        if let Some(decals) = &mut self.material_decals {
            decals.update(runtime, camera.clip, extent);
            frame.material_decals = Some(decals);
        }
        frame.guide_end = Some(guide_end);
        frame.textured_start = textured_start as u32;
        frame.font_blend = show_ui && scene.uses_shaped_ui_font();
        frame.font_effects = show_ui
            && self
                .runtime_ui
                .as_ref()
                .is_some_and(|ui| ui.has_text_effects());
        frame.screen_images = self
            .runtime_ui
            .as_ref()
            .filter(|_| show_ui && extent.has_area())
            .and_then(|ui| ui.image_draws());
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anyhow::Context;
    use glam::{Mat4, Vec3};
    use zeph_rhi::{AlphaMode, LightingUniforms, TextureSlots};

    use crate::{EntityEditorState, NavigationCommand, SceneTextureCache};

    use super::*;

    const SIZE: Extent = Extent {
        width: 960,
        height: 600,
    };

    const ATTACHED_LIGHTS: &[u8] = br#"{
        "version":1,"title":"Attached lights","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "hdr":{"local_lights":[
                {"name":"Attached spot","attached_to":"anchor","position":[1,0.5,-1],
                 "color":[0,1,1],"intensity":1,"range":8,"casts_shadows":true,
                 "spot":{"direction":[1,1,0],"inner_degrees":15,"outer_degrees":35}},
                {"name":"Static point","position":[0,1,0],"color":[1,1,1],
                 "intensity":2,"range":4},
                {"name":"Attached point","attached_to":"anchor","position":[-1,0,1],
                 "color":[1,0,0],"intensity":3,"range":6,"casts_shadows":true},
                {"name":"Static spot","position":[0,2,0],"color":[0,1,0],
                 "intensity":4,"range":3,"casts_shadows":true,
                 "spot":{"direction":[0,-1,0],"inner_degrees":15,"outer_degrees":35}}
            ]},
            "geometry":{"type":"entities","entities":[
                {"id":"root","name":"Root","transform":{
                    "translation":[3,2,1],"rotation_degrees":[0,0,90],"scale":[2,3,1]}},
                {"id":"anchor","name":"Light anchor","parent":"root","transform":{
                    "translation":[1,1,1],"rotation_degrees":[0,0,90],"scale":[1,2,-1]}},
                {"id":"receiver","name":"Receiver","visual":{"type":"cube"}}
            ]}
        }]
    }"#;

    fn attached_light_frame(
        renderer: &mut SceneRenderer,
        project: &Project,
        elapsed: Duration,
    ) -> Result<LightingUniforms> {
        renderer
            .frame(project, SIZE, elapsed)?
            .with_frame(None, |frame| {
                frame.validate()?;
                Ok(frame.lighting.context("missing scene HDR data")?.uniforms)
            })
    }

    fn assert_light_pose(
        uniforms: &LightingUniforms,
        index: usize,
        position: Vec3,
        direction: Vec3,
    ) {
        let light = uniforms.local_lights[index];
        assert!(Vec3::from_slice(&light.position_range).abs_diff_eq(position, 3e-6));
        if light.cone[1] == 1.0 {
            assert!(Vec3::from_slice(&light.direction_inner_cos).abs_diff_eq(direction, 3e-6));
        }
        let matrix =
            Mat4::from_cols_array_2d(&uniforms.local_shadows.matrices[light.cone[2] as usize - 1]);
        let clip = matrix * (position + direction).extend(1.0);
        assert!(clip.truncate().truncate().abs().max_element() < 1e-5 && clip.w > 0.0);
    }

    #[test]
    fn attached_lights_follow_nonvisual_child_poses_in_preview_and_play() -> Result<()> {
        let project = Project::read_manifest(ATTACHED_LIGHTS)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        let mut authored = SceneRenderer::authored(&project, 0)?;
        let mut draft = project.scenes[0]
            .entities()
            .context("missing entities")?
            .clone();
        let translation = Vec3::new(2.0, -1.0, 3.0);
        let root = draft
            .entities
            .iter_mut()
            .find(|entity| entity.id == "root")
            .context("missing root")?;
        root.transform.translation =
            (Vec3::from_array(root.transform.translation) + translation).to_array();
        let mut preview = SceneRenderer::preview_entities(&project, 0, &draft)?;
        let spot_pos = Vec3::new(-3.0, 2.0, 3.0);
        let spot_dir = Vec3::new(-0.6, -0.8, 0.0);
        let point_pos = Vec3::new(3.0, 4.0, 1.0);
        for (renderer, offset) in [
            (&mut play, Vec3::ZERO),
            (&mut authored, Vec3::ZERO),
            (&mut preview, translation),
        ] {
            let frame = attached_light_frame(renderer, &project, Duration::ZERO)?;
            assert_eq!(frame.local_light_count[0], 4);
            assert_eq!(frame.local_shadows.counts[0], 8);
            assert_eq!(
                frame.local_lights.map(|light| light.cone[2]),
                [1.0, 0.0, 2.0, 8.0, 0.0, 0.0, 0.0, 0.0]
            );
            assert_light_pose(&frame, 0, spot_pos + offset, spot_dir);
            assert_light_pose(&frame, 2, point_pos + offset, Vec3::X);
            assert_eq!(frame.local_lights[0].position_range[3], 8.0);
            assert_eq!(frame.local_lights[0].color_intensity, [0.0, 1.0, 1.0, 1.0]);
            assert_eq!(frame.local_lights[2].position_range[3], 6.0);
            assert_eq!(
                frame.local_lights[0].direction_inner_cos[3],
                frame.local_lights[3].direction_inner_cos[3]
            );
            assert_eq!(frame.local_lights[0].cone[0], frame.local_lights[3].cone[0]);
        }
        let root = play
            .authored_geometry
            .as_ref()
            .and_then(|authored| {
                authored
                    .entities()
                    .find_map(|(entity, id)| (id == "root").then_some(entity))
            })
            .context("missing runtime root")?;
        play.runtime
            .as_mut()
            .context("missing runtime")?
            .publish_translation(root, Vec3::new(3.0, 2.0, 1.0) + translation)?;
        let moved = attached_light_frame(&mut play, &project, Duration::from_secs(1))?;
        assert_light_pose(&moved, 0, spot_pos + translation, spot_dir);
        assert_light_pose(&moved, 2, point_pos + translation, Vec3::X);
        let unchanged = attached_light_frame(&mut play, &project, Duration::from_secs(1))?;
        assert_eq!(
            moved.local_shadows.matrices,
            unchanged.local_shadows.matrices
        );
        Ok(())
    }

    #[test]
    fn hidden_and_out_of_budget_attachment_poses_leave_no_shadow_slots() -> Result<()> {
        let mut manifest: serde_json::Value = serde_json::from_slice(ATTACHED_LIGHTS)?;
        manifest["scenes"][0]["geometry"]["editor_states"] =
            serde_json::json!({"root": EntityEditorState { hidden: true, locked: false }});
        let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
        let assert_static_lights = |uniforms: LightingUniforms| {
            assert_eq!(uniforms.local_light_count[0], 2);
            assert_eq!(uniforms.local_shadows.counts[0], 1);
            assert_eq!(
                uniforms.local_lights[0].position_range,
                [0.0, 1.0, 0.0, 4.0]
            );
            assert_eq!(
                uniforms.local_lights[1].position_range,
                [0.0, 2.0, 0.0, 3.0]
            );
            assert_light_pose(&uniforms, 1, Vec3::new(0.0, 2.0, 0.0), Vec3::NEG_Y);
            assert!(
                uniforms.local_lights[2..]
                    .iter()
                    .all(|light| light.position_range == [0.0; 4])
            );
            assert!(
                uniforms.local_shadows.matrices[1..]
                    .iter()
                    .all(|matrix| *matrix == [[0.0; 4]; 4])
            );
        };
        let mut authored = SceneRenderer::authored(&project, 0)?;
        assert_static_lights(attached_light_frame(
            &mut authored,
            &project,
            Duration::ZERO,
        )?);
        let mut play = SceneRenderer::new(&project, 0)?;
        let start = attached_light_frame(&mut play, &project, Duration::ZERO)?;
        assert_eq!(start.local_light_count[0], 4);
        let root = play
            .authored_geometry
            .as_ref()
            .and_then(|authored| {
                authored
                    .entities()
                    .find_map(|(entity, id)| (id == "root").then_some(entity))
            })
            .context("missing runtime root")?;
        play.runtime
            .as_mut()
            .context("missing runtime")?
            .set_subtree_visible(root, false)?;
        assert_static_lights(attached_light_frame(&mut play, &project, Duration::ZERO)?);
        play.runtime
            .as_mut()
            .context("missing runtime")?
            .set_subtree_visible(root, true)?;
        assert_eq!(
            attached_light_frame(&mut play, &project, Duration::ZERO)?
                .local_shadows
                .counts[0],
            8
        );
        play.runtime
            .as_mut()
            .context("missing runtime")?
            .publish_translation(root, Vec3::new(10010.0, 2.0, 1.0))?;
        assert_static_lights(attached_light_frame(&mut play, &project, Duration::ZERO)?);
        play.runtime
            .as_mut()
            .context("missing runtime")?
            .publish_translation(root, Vec3::new(3.0, 2.0, 1.0))?;
        assert_eq!(
            attached_light_frame(&mut play, &project, Duration::ZERO)?
                .local_shadows
                .matrices,
            start.local_shadows.matrices
        );
        Ok(())
    }

    #[test]
    fn indexed_light_anchor_moves_without_repacking_static_geometry() -> Result<()> {
        use crate::editing::{EditCommand, EditSession};

        let mut manifest: serde_json::Value = serde_json::from_slice(ATTACHED_LIGHTS)?;
        manifest["scenes"][0]["source_mesh_coordinates"] = true.into();
        let bytes = serde_json::to_vec(&manifest)?;
        let mut edit = EditSession::read_manifest(bytes.as_slice())?;
        let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
        let sample = |renderer: &mut SceneRenderer, project: &Project| -> Result<_> {
            let frame = renderer.frame_at_current_pose(project, SIZE, Duration::ZERO)?;
            let batch = frame.visibility.context("missing indexed mesh")?;
            let lighting = frame.lighting.context("missing indexed lighting")?;
            lighting.validate()?;
            Ok((
                batch.mesh().unwrap().clone(),
                batch.resident_instances().unwrap().clone(),
                lighting.uniforms,
            ))
        };
        let (mesh, residents, initial) = sample(&mut renderer, edit.project())?;
        assert_eq!(initial.local_light_count[0], 4);
        assert_eq!(initial.local_shadows.counts[0], 8);
        assert_light_pose(
            &initial,
            0,
            Vec3::new(-3.0, 2.0, 3.0),
            Vec3::new(-0.6, -0.8, 0.0),
        );

        let root = edit.project().scenes[0].entities().unwrap().entities[0].transform;
        edit.begin_transaction()?;
        assert!(renderer.begin_indexed_translation(edit.project(), &["root"])?);
        assert!(!renderer.update_indexed_translation(edit.project())?);
        edit.preview_transaction([EditCommand::SetEntityTransform {
            scene: "workshop".into(),
            entity: "root".into(),
            transform: crate::EntityTransform {
                translation: [5.0, 1.0, 4.0],
                ..root
            },
        }])?;
        assert!(renderer.update_indexed_translation(edit.project())?);
        let (moved_mesh, moved_residents, moved) = sample(&mut renderer, edit.project())?;
        assert!(moved_mesh.same_allocation(&mesh));
        assert!(moved_residents.same_allocation(&residents));
        assert_eq!(moved.light_matrix, initial.light_matrix);
        assert_light_pose(
            &moved,
            0,
            Vec3::new(-1.0, 1.0, 6.0),
            Vec3::new(-0.6, -0.8, 0.0),
        );
        let mut rebuilt = SceneRenderer::authored(edit.project(), 0)?;
        let (_, _, expected) = sample(&mut rebuilt, edit.project())?;
        assert_eq!(
            moved.local_shadows.matrices,
            expected.local_shadows.matrices
        );
        edit.cancel_transaction()?;
        assert!(renderer.finish_indexed_translation(edit.project())?);
        let (_, still_resident, restored) = sample(&mut renderer, edit.project())?;
        assert!(still_resident.same_allocation(&residents));
        assert_eq!(
            restored.local_shadows.matrices,
            initial.local_shadows.matrices
        );

        manifest["scenes"][0]["geometry"]["editor_states"] =
            serde_json::json!({"root":{"hidden":true}});
        let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
        let (_, _, authored) = sample(&mut SceneRenderer::authored(&project, 0)?, &project)?;
        let (_, _, play) = sample(&mut SceneRenderer::new(&project, 0)?, &project)?;
        assert_eq!(authored.local_light_count[0], 2);
        assert_eq!(authored.local_shadows.counts[0], 1);
        assert_eq!(play.local_shadows.matrices, initial.local_shadows.matrices);
        Ok(())
    }

    #[test]
    fn gameplay_hdr_submits_guides_and_hud_as_separate_layers() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        for (id, minimum, has_hud) in [
            ("navigation-course", 36, true),
            ("baked-navigation", 6, false),
            ("lane-battle", 144, true),
            ("duel-lab", 96, true),
            ("arcade-range", 6, true),
            ("ability-trial", 144, true),
        ] {
            let index = project.scene_index(Some(id))?;
            let scene = &project.scenes[index];
            let mut renderer = SceneRenderer::new(&project, index)?;
            if matches!(id, "navigation-course" | "baked-navigation") {
                renderer.navigation_command(NavigationCommand::SelectAll)?;
            }
            let mut handles = TextureSlots::default();
            let mut textures = SceneTextureCache::default();
            renderer.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
            renderer
                .frame(&project, SIZE, Duration::ZERO)?
                .with_textures(&textures, scene.texture_id(), |frame| {
                    frame.validate()?;
                    let mut guides = frame.draws.iter().filter(|draw| draw.is_hdr_world_guide());
                    let guide = guides
                        .next()
                        .with_context(|| format!("{id} has no HDR guides"))?;
                    assert!(guide.vertex_count >= minimum, "{id}");
                    assert!(guides.next().is_none(), "{id}");
                    assert_eq!(
                        frame.draws.iter().any(zeph_rhi::Draw::is_hdr_overlay),
                        has_hud,
                        "{id}"
                    );
                    Ok(())
                })?;
        }
        Ok(())
    }

    #[test]
    fn hdr_composition_submits_projected_particles_and_ui_after_material_geometry() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("hdr-composition-workshop"))?;
        let scene = &project.scenes[index];
        let mut renderer = SceneRenderer::new(&project, index)?;
        let mut handles = TextureSlots::default();
        let mut textures = SceneTextureCache::default();
        renderer.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
        for tick in 0..60 {
            renderer.frame_at_current_pose(
                &project,
                SIZE,
                Duration::from_secs_f64(tick as f64 / 60.0),
            )?;
        }
        let frame = renderer.frame_at_current_pose(&project, SIZE, Duration::from_secs(1))?;
        assert!(frame.particle_count() > 0);
        frame.with_textures(&textures, scene.texture_id(), |frame| {
            frame.validate()?;
            let prefix = frame.material_details.len();
            assert!(prefix > 0 && prefix < frame.vertices.len());
            let lighting = frame.lighting.context("missing scene HDR data")?;
            let clip_from_world = Mat4::from_cols_array_2d(&lighting.uniforms.camera_matrix);
            assert!(
                frame
                    .draws
                    .last()
                    .is_some_and(zeph_rhi::Draw::is_hdr_overlay)
            );
            assert!(
                frame
                    .draws
                    .iter()
                    .any(|draw| draw.is_hdr_overlay() && draw.texture.is_some())
            );
            let mut particles = 0;
            for draw in frame.draws.iter().filter(|draw| draw.is_particle()) {
                particles += draw.vertex_count;
                let start = draw.first_vertex as usize;
                for vertex in &frame.vertices[start..start + draw.vertex_count as usize] {
                    let world = Vec3::from_slice(&vertex.normal_roughness);
                    let expected = clip_from_world * world.extend(1.0);
                    let actual = glam::Vec4::from_array(vertex.clip_position);
                    assert!((actual - expected).abs().max_element() < 5e-5);
                }
            }
            assert!(particles > 0);
            Ok(())
        })
    }

    #[test]
    fn entity_hdr_draws_all_material_modes_and_keeps_authored_picking() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("hdr-entity-workshop"))?;
        let mut renderer = SceneRenderer::authored(&project, index)?;
        let mut handles = TextureSlots::default();
        let mut textures = SceneTextureCache::default();
        renderer.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
        let scene = &project.scenes[index];
        let frame = renderer.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        frame.with_textures(&textures, None, |frame| {
            frame.validate()?;
            let lighting = frame.lighting.context("missing scene HDR data")?;
            assert!(lighting.uses_ao());
            assert!(lighting.uses_bloom());
            assert!(lighting.uses_cascaded_shadows());
            assert_eq!(lighting.uniforms.local_light_count[0], 2);
            assert!(lighting.vertices.len() > 36);
            for mode in [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Blend] {
                assert!(frame.draws.iter().any(|draw| draw.alpha == mode));
            }
            assert!(
                frame
                    .material_uvs
                    .iter()
                    .zip(frame.vertices)
                    .any(|(uvs, vertex)| { uvs.normal != vertex.uv })
            );
            assert!(
                frame
                    .material_details
                    .iter()
                    .any(|detail| detail.emissive_occlusion[0] > 0.0)
            );
            Ok(())
        })?;

        let picking = renderer
            .authored_pick_frame(SIZE)
            .context("missing HDR pick frame")?;
        let entities = scene.entities().context("missing authored HDR entities")?;
        let position = |id| -> Result<_> {
            Ok(entities
                .world_transforms(id)?
                .context("missing authored pose")?
                .world
                .w_axis)
        };
        let beacon_pixel = picking
            .view()
            .project(position("beacon")?.truncate().to_array())
            .context("beacon center is outside the viewport")?;
        assert_eq!(picking.pick(beacon_pixel), Some("beacon"));
        let terrain_pixel = picking
            .view()
            .project([0.0, -0.86, 0.15])
            .context("terrain is clipped")?;
        let hit = renderer
            .terrain_hit(SIZE, terrain_pixel)
            .context("missing HDR terrain hit")?;
        assert!((hit[1] + 0.86).abs() < 0.02);
        renderer.frame_at_current_pose(&project, Extent::default(), Duration::ZERO)?;
        assert!(renderer.authored_pick_frame(SIZE).is_none());
        assert!(renderer.terrain_hit(SIZE, terrain_pixel).is_none());
        Ok(())
    }

    #[test]
    fn empty_hdr_scene_and_off_origin_shadow_bounds_validate() -> Result<()> {
        let source = |entities| {
            format!(
                r#"{{"version":1,"title":"HDR","default_scene":"test","scenes":[{{
                    "id":"test","title":"Test","background":[0.03,0.04,0.05],
                    "hdr":{{}},"geometry":{{"type":"entities","entities":{entities}}}
            }}]}}"#
            )
        };
        for entities in [
            "[]",
            r#"[{"id":"distant","name":"Distant","visual":{"type":"cube"},
               "transform":{"translation":[65536,-25,-50000],"scale":[2,1,-1]}}]"#,
        ] {
            let manifest = source(entities);
            let project = Project::read_manifest(manifest.as_bytes())?;
            let mut renderer = SceneRenderer::authored(&project, 0)?;
            let frame = renderer.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
            frame.with_frame(None, |frame| {
                frame.validate()?;
                let lighting = frame.lighting.context("missing scene HDR data")?;
                assert_eq!(
                    lighting.vertices.len(),
                    if entities == "[]" { 0 } else { 36 }
                );
                let shadow = Mat4::from_cols_array_2d(&lighting.uniforms.light_matrix);
                for vertex in lighting.vertices {
                    let position = shadow * Vec3::from_array(vertex.position).extend(1.0);
                    assert!(position.x.abs() <= 1.0 && position.y.abs() <= 1.0);
                    assert!((0.0..=1.0).contains(&position.z));
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}
