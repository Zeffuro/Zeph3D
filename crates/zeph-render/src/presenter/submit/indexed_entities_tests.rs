use serde_json::json;
use zeph_rhi::{Extent, TextureSlots, VisibilityView};

use crate::{
    AuthoredBatching, SceneRenderer,
    editing::{EditCommand, EditSession},
    settings::{FoliageDensityMode, SceneEffect, SettingsLayers, SettingsPatch},
};

use super::*;

#[test]
fn standard_indexed_rigid_2d_uses_runtime_body_translation() -> Result<()> {
    let mut entities = vec![
        json!({"id":"body","name":"Body","components":[
            {"type":"zeph/character-body-2d","version":1},
            {"type":"zeph/circle-collider-2d","version":1},
            {"type":"zeph/top-down-movement","version":1}
        ]}),
        json!({"id":"visual","name":"Visual","parent":"body","visual":{"type":"cube"}}),
    ];
    entities.extend(
        (0..(zeph_rhi::MAX_VERTICES / crate::geometry::CUBE_VERTICES + 1)).map(|index| {
            json!({"id":format!("cube-{index}"),"name":"Cube","visual":{"type":"cube"},
            "transform":{"translation":[20.0 + index as f32,0.0,0.0]}})
        }),
    );
    let manifest = json!({"version":1,"title":"Indexed XY","default_scene":"main","scenes":[
        {"id":"main","title":"Main","background":[0,0,0],"projection":"orthographic",
         "geometry":{"type":"entities","entities":entities}}
    ]});
    let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let sample = |renderer: &mut SceneRenderer, time| -> Result<f32> {
        let frame = renderer.frame_at_current_pose(
            &project,
            Extent {
                width: 640,
                height: 480,
            },
            time,
        )?;
        Ok(frame
            .visibility
            .expect("indexed frame")
            .instances()
            .iter()
            .map(|instance| instance.center_half_size[0])
            .min_by(f32::total_cmp)
            .unwrap())
    };
    let x = sample(&mut renderer, Duration::ZERO)?;
    let mut router = zeph_input::Router::new(project.input_map())?;
    router.keyboard_button(zeph_input::Key::D, true, Default::default())?;
    for tick in 0..10 {
        renderer.apply_action_input(&router.next_tick())?;
        crate::action_replay::advance_replay_tick(&mut renderer, tick)?;
    }
    let position = renderer.physics_2d_snapshot().unwrap().bodies[0].position[0];
    let moved = sample(&mut renderer, Duration::from_millis(167))? - x;
    assert!(position > 0.6 && (moved - position).abs() < 1e-5);
    Ok(())
}

#[test]
fn indexed_rigid_player_body_moves_with_the_character() -> Result<()> {
    let mut scene = json!({
        "id":"main","title":"Main","background":[0,0,0],"hdr":{},
        "geometry":{"type":"entities",
            "character":{"actor":"actor","colliders":[]},
            "terrain":crate::TerrainSettings::default(),
            "entities":[
                {"id":"actor","name":"Actor","transform":{"translation":[0,1,0]}},
                {"id":"body","name":"Body","parent":"actor",
                 "transform":{"translation":[0,0.5,0],"scale":[0.3,0.5,0.3]},
                 "visual":{"type":"cube"}}
            ]
        }
    });
    let count = zeph_rhi::MAX_VERTICES / crate::geometry::CUBE_VERTICES + 1;
    let entities = scene["geometry"]["entities"].as_array_mut().unwrap();
    entities.extend((0..count).map(|index| {
        json!({
            "id":format!("prop-{index}"),"name":format!("Prop {index}"),
            "transform":{"translation":[10.0+index as f32,1,0]},"visual":{"type":"cube"}
        })
    }));
    let manifest = serde_json::to_vec(&json!({
        "version":1,"title":"Indexed player","default_scene":"main","scenes":[scene],
    }))?;
    let project = Project::read_manifest(&manifest[..])?;
    let extent = Extent {
        width: 640,
        height: 400,
    };
    let mut renderer = SceneRenderer::new(&project, 0)?;
    assert!(renderer.uses_indexed_entities());
    let sample = |renderer: &mut SceneRenderer, elapsed| -> Result<Vec<[f32; 4]>> {
        let frame = renderer.frame_at_current_pose(&project, extent, elapsed)?;
        let visibility = frame.visibility.expect("indexed frame");
        Ok(visibility
            .instances()
            .iter()
            .map(|instance| instance.center_half_size)
            .collect())
    };
    let first = sample(&mut renderer, Duration::ZERO)?;
    for _ in 0..30 {
        renderer.apply_input(&zeph_input::PlayerActions::default())?;
    }
    let next = sample(&mut renderer, Duration::from_millis(500))?;
    let changed: Vec<_> = first
        .iter()
        .zip(&next)
        .filter(|(old, new)| old != new)
        .collect();
    assert_eq!(changed.len(), 1);
    let (before, after) = changed[0];
    assert!((before[1] - after[1]) > 0.8);
    let character = renderer.character_snapshot().unwrap();
    assert!(character.grounded);
    let body_offset = Vec3::from_array([0.0, 0.5, 0.0]);
    assert!(
        Vec3::new(after[0], after[1], after[2])
            .abs_diff_eq(Vec3::from_array(character.feet) + body_offset, 1e-5)
    );
    Ok(())
}

#[test]
fn authored_batching_reports_the_renderer_decision() -> Result<()> {
    let mut project = Project::read_manifest(
        br#"{
        "version":1,"title":"Batching","default_scene":"world","scenes":[
            {"id":"world","title":"World","background":[0,0,0],"hdr":{},
             "geometry":{"type":"entities","entities":[
                 {"id":"cube","name":"Cube","visual":{"type":"cube"}}
             ]}},
            {"id":"input","title":"Input","background":[0,0,0],
             "geometry":{"type":"input_workshop"}}
        ]
    }"#
        .as_slice(),
    )?;
    assert_eq!(
        SceneRenderer::authored(&project, 1)?.authored_batching(),
        None
    );
    let original = SceneRenderer::authored(&project, 0)?;
    assert_eq!(
        original.authored_batching(),
        Some(AuthoredBatching::BelowThreshold)
    );

    let mut draft = project.scenes[0].entities().unwrap().clone();
    draft
        .particle_emitters
        .insert("cube".to_owned(), Default::default());
    assert_eq!(
        SceneRenderer::preview_entities(&project, 0, &draft)?.authored_batching(),
        Some(AuthoredBatching::ParticleEmitters)
    );

    let hdr = project.scenes[0].hdr.take();
    let ldr = original.rebuild_authored(&project, 0)?;
    assert_eq!(
        ldr.authored_batching(),
        Some(AuthoredBatching::BelowThreshold)
    );
    project.scenes[0].hdr = hdr;
    project.scenes[0].source_mesh_coordinates = true;
    let indexed = ldr.rebuild_authored(&project, 0)?;
    assert_eq!(indexed.authored_batching(), Some(AuthoredBatching::Indexed));
    assert!(indexed.uses_indexed_entities());

    draft.particle_emitters.clear();
    draft.entities.clear();
    assert!(project.uses_authored_indexed(0, &draft)?);
    let empty = SceneRenderer::preview_entities(&project, 0, &draft)?;
    assert_eq!(
        empty.authored_batching(),
        Some(AuthoredBatching::NoVisibleCompatibleGeometry)
    );
    assert!(!empty.uses_indexed_entities());
    Ok(())
}

#[test]
fn waystation_scout_motion_and_picking_share_resident_scenery() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../projects/showcase/waystation.project.json");
    let mut project = Project::load_manifest(&path)?;
    let index = project.scene_index(Some("waystation"))?;
    let definition = project.scenes[index].entities().unwrap();
    assert!(!project.uses_authored_indexed(index, definition)?);
    let crate::Geometry::Entities(definition) = &mut project.scenes[index].geometry else {
        unreachable!("Waystation is an entity scene");
    };
    let extra = zeph_rhi::MAX_VERTICES / crate::geometry::CUBE_VERTICES + 1;
    definition
        .entities
        .extend((0..extra).map(|i| crate::Entity {
            id: format!("distant-scenery-{i}"),
            name: format!("Distant scenery {i}"),
            parent: None,
            transform: crate::EntityTransform {
                translation: [1000.0 + i as f32, 0.0, 0.0],
                ..Default::default()
            },
            visual: Some(crate::EntityVisual::Cube),
            components: Default::default(),
        }));
    let mut renderer = SceneRenderer::new(&project, index)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
    let terrain = project.scenes[index]
        .entities()
        .unwrap()
        .terrain
        .as_ref()
        .unwrap()
        .vertex_budget();
    let extent = Extent {
        width: 960,
        height: 540,
    };
    let mut history = super::super::MotionHistory::default();
    let (frame, motion) = renderer.frame_at_current_pose_with_motion(
        &project,
        extent,
        Duration::ZERO,
        None,
        &mut history,
    )?;
    assert!(!motion.as_ref().unwrap().continuous);
    let flat = frame.lighting.unwrap().vertices;
    assert!(flat.len() > terrain);
    let previous = flat.to_vec();
    let (mesh, resident) =
        frame.with_textures(&textures, project.scenes[index].texture_id(), |frame| {
            frame.validate()?;
            assert!(frame.draws.iter().copied().any(Draw::is_solid_hdr_material));
            assert!(
                frame
                    .hdr_composition_draws()
                    .iter()
                    .any(Draw::is_hdr_overlay)
            );
            let batch = frame.visibility.unwrap();
            assert_eq!(batch.instance_count(), 32 + extra);
            Ok((
                batch.mesh().unwrap().clone(),
                batch.resident_instances().unwrap().clone(),
            ))
        })?;
    let picking = renderer.authored_pick_frame(extent).unwrap();
    let avatar = &previous[terrain..];
    assert!(avatar.as_chunks::<3>().0.iter().any(|face| {
        let center = face
            .iter()
            .map(|vertex| Vec3::from_array(vertex.position))
            .sum::<Vec3>()
            / 3.0;
        picking
            .view()
            .project(center.to_array())
            .is_some_and(|pixel| picking.overlapping(pixel).contains(&"scout-avatar"))
    }));
    history.commit();
    let move_forward = serde_json::from_value(json!({
        "held": ["move_forward"], "pressed": [], "released": []
    }))?;
    for _ in 0..10 {
        renderer.apply_input(&move_forward)?;
    }
    let (frame, motion) = renderer.frame_at_current_pose_with_motion(
        &project,
        extent,
        Duration::from_millis(167),
        None,
        &mut history,
    )?;
    let batch = frame.visibility.unwrap();
    assert!(batch.mesh().unwrap().same_allocation(&mesh));
    assert!(
        batch
            .resident_instances()
            .unwrap()
            .same_allocation(&resident)
    );
    let flat = frame.lighting.unwrap().vertices;
    assert!(
        flat[..terrain]
            .iter()
            .zip(&previous)
            .all(|(next, old)| next.position == old.position)
    );
    assert!(
        flat[terrain..]
            .iter()
            .zip(&previous[terrain..])
            .any(|(next, old)| next.position != old.position)
    );
    let motion = motion.unwrap();
    assert!(motion.continuous);
    let motion = motion.hdr.unwrap();
    assert!(motion.materials.is_empty());
    assert_eq!(motion.flat.len(), flat.len());
    assert!(
        motion.flat[terrain..]
            .iter()
            .all(|vertex| vertex.history_valid != 0)
    );
    Ok(())
}

#[test]
fn sculpting_terrain_keeps_indexed_geometry_and_updates_picking() -> Result<()> {
    let terrain = crate::TerrainSettings {
        origin: [-4.0, -2.0, -4.0],
        ..Default::default()
    };
    let mut session = EditSession::read_manifest(
        &serde_json::to_vec(&json!({
            "version": 1, "title": "Mixed", "default_scene": "mixed", "scenes": [{
                "id": "mixed", "title": "Mixed", "background": [0,0,0], "hdr": {},
                "geometry": {"type": "entities", "terrain": terrain, "entities": [
                    {"id": "grass", "name": "Grass", "visual": {"type": "cube"},
                     "components": [{"type": "zeph/foliage-wind", "version": 1}]}
                ]}
            }]
        }))?[..],
    )?;
    let extent = Extent {
        width: 800,
        height: 600,
    };
    let mut renderer = SceneRenderer::authored(session.project(), 0)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(session.project(), &mut textures, |_| Ok(slots.insert(())))?;
    let initial_mesh = renderer
        .frame_at_current_pose(session.project(), extent, Duration::ZERO)?
        .with_textures(&textures, None, |frame| {
            frame.validate()?;
            assert_eq!(
                frame.lighting.unwrap().vertices.len(),
                terrain.vertex_budget()
            );
            Ok(frame.visibility.unwrap().mesh().unwrap().clone())
        })?;
    let terrain_point = [2.0, -2.0, 0.0];
    let get_hit = |renderer: &SceneRenderer, point| {
        let pixel = renderer
            .authored_pick_frame(extent)
            .unwrap()
            .view()
            .project(point)
            .unwrap();
        renderer.terrain_hit(extent, pixel).unwrap()
    };
    assert!((get_hit(&renderer, terrain_point)[1] + 2.0).abs() < 0.001);
    session.execute(EditCommand::SculptTerrain {
        scene: "mixed".into(),
        brush: crate::TerrainBrush {
            center: [2.0, 0.0],
            radius: 1.0,
            amount: 0.5,
        },
    })?;
    let mut edited = renderer.rebuild_authored(session.project(), 0)?;
    let frame = edited.frame_at_current_pose(session.project(), extent, Duration::ZERO)?;
    assert!(
        frame
            .visibility
            .unwrap()
            .mesh()
            .unwrap()
            .same_allocation(&initial_mesh)
    );
    assert!((get_hit(&edited, [2.0, -1.5, 0.0])[1] + 1.5).abs() < 0.001);
    let extent_without_area = Extent::default();
    edited.frame_at_current_pose(session.project(), extent_without_area, Duration::ZERO)?;
    assert!(edited.terrain_hit(extent, [400.0, 300.0]).is_none());
    Ok(())
}

#[test]
fn standard_indexed_terrain_and_bitmap_hud_cover_the_stream_in_order() -> Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut project = Project::load(&root)?;
    let hud = project.scene_index(Some("runtime-ui"))?;
    let index = project.scene_index(Some("title-screen"))?;
    project.scenes[index].runtime_ui = project.scenes[hud].runtime_ui.clone();
    let scene = &mut project.scenes[index];
    scene.hdr = None;
    scene.source_mesh_coordinates = true;
    let crate::Geometry::Entities(entities) = &mut scene.geometry else {
        unreachable!("title screen is an entity scene");
    };
    let terrain = crate::TerrainSettings::default();
    let terrain_count = terrain.vertex_budget();
    entities.terrain = Some(terrain);

    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut renderer = SceneRenderer::authored(&project, index)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
    renderer
        .frame_at_current_pose(&project, extent, Duration::ZERO)?
        .with_textures(&textures, project.scenes[index].texture_id(), |frame| {
            frame.validate()?;
            assert!(frame.visibility.is_some());
            assert!(frame.lighting.is_none());
            let (terrain, overlays) = frame.stream_draws().split_first().unwrap();
            assert_eq!(terrain.vertex_count as usize, terrain_count);
            assert!(terrain.texture.is_none());
            assert!(overlays.iter().all(|draw| draw.is_screen_overlay()));
            assert!(overlays.iter().any(|draw| draw.raster_texture().is_some()));
            Ok(())
        })?;
    let pick = renderer.authored_pick_frame(extent).unwrap();
    let point = [0.35, 0.0, -0.23];
    let cursor = pick.view().project(point).unwrap();
    assert!(
        Vec3::from_array(renderer.terrain_hit(extent, cursor).unwrap())
            .abs_diff_eq(Vec3::from_array(point), 1e-4)
    );
    Ok(())
}

#[test]
fn runtime_shadow_override_restores_authored_shadows_and_preserves_lighting() -> Result<()> {
    let project = Project::read_manifest(br#"{
        "version":1,"title":"Shadows","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "hdr":{"sun_intensity":1.0,"local_lights":[{
                "name":"Lantern","position":[0,2,0],"color":[1,1,1],
                "intensity":4,"range":10,"casts_shadows":true
            }]},
            "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube","visual":{"type":"cube"}}]}}]
    }"#.as_slice())?;
    let mut scene = SceneRenderer::authored(&project, 0)?;
    let extent = Extent {
        width: 640,
        height: 360,
    };
    let authored = scene
        .frame_at_current_pose(&project, extent, Duration::ZERO)?
        .lighting
        .unwrap()
        .uniforms;
    assert_eq!(authored.local_shadows.counts[0], 6);
    let patch = SettingsPatch {
        shadows: Some(SceneEffect::Off),
        ..SettingsPatch::default()
    };
    assert!(
        scene.apply_runtime_effects(
            SettingsLayers {
                launch: Some(&patch),
                ..SettingsLayers::default()
            }
            .effective()
        )
    );
    let frame = scene.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    let lighting = frame.lighting.unwrap();
    lighting.validate()?;
    assert!(!lighting.needs_directional_shadow_depth());
    assert!(!lighting.uses_local_shadows());
    assert_eq!(lighting.uniforms.sun, authored.sun);
    assert_eq!(
        lighting.uniforms.local_light_count[0],
        authored.local_light_count[0]
    );
    assert_eq!(
        lighting.uniforms.local_lights[0].color_intensity,
        authored.local_lights[0].color_intensity
    );
    assert!(scene.apply_runtime_effects(SettingsLayers::default().effective()));
    let restored = scene
        .frame_at_current_pose(&project, extent, Duration::ZERO)?
        .lighting
        .unwrap();
    assert!(restored.needs_directional_shadow_depth());
    assert_eq!(restored.local_shadow_face_count(), 6);
    Ok(())
}

#[test]
fn scene_effect_preview_keeps_indexed_geometry_and_rejects_invalid_drafts() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
            "version":1,"title":"Preview","default_scene":"preview",
            "scenes":[{"id":"preview","title":"Preview","background":[0,0,0],
                "hdr":{"grade":{"saturation":0.8}},
                "geometry":{"type":"entities","entities":[
                    {"id":"cube","name":"Cube","visual":{"type":"cube"},
                     "components":[{"type":"zeph/foliage-wind","version":1}]}
                ]}}]
        }"#
        .as_slice(),
    )?;
    let authored = crate::SceneEffects::from_scene(&project.scenes[0]).unwrap();
    let mut scene = SceneRenderer::authored(&project, 0)?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let time = Duration::ZERO;
    let before = scene.frame_at_current_pose(&project, extent, time)?;
    let resident = before
        .visibility
        .unwrap()
        .resident_instances()
        .unwrap()
        .clone();
    let base_grade = before.lighting.unwrap().uniforms.grade;
    let mut draft = authored;
    draft.grade.as_mut().unwrap().saturation = 0.25;
    assert!(scene.set_effect_preview(authored, draft));
    let preview = scene.frame_at_current_pose(&project, extent, time)?;
    assert!(
        preview
            .visibility
            .unwrap()
            .resident_instances()
            .unwrap()
            .same_allocation(&resident)
    );
    assert_eq!(
        preview.lighting.unwrap().uniforms.grade.contrast_saturation[1],
        0.25
    );
    assert_eq!(project.scenes[0].grade(), authored.grade);

    draft.grade.as_mut().unwrap().saturation = f32::NAN;
    assert!(scene.set_effect_preview(authored, draft));
    let restored = scene.frame_at_current_pose(&project, extent, time)?;
    assert_eq!(
        restored
            .lighting
            .unwrap()
            .uniforms
            .grade
            .contrast_saturation,
        base_grade.contrast_saturation
    );
    Ok(())
}

#[test]
fn authored_foliage_density_changes_camera_membership_without_changing_slots() -> Result<()> {
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut manifest = json!({
        "version": 1, "title": "Meadow", "default_scene": "meadow", "scenes": [{
            "id": "meadow", "title": "Meadow", "background": [0,0,0], "hdr": {},
            "geometry": {"type": "entities", "entities": [
                {"id": "grass", "name": "Grass", "visual": {"type": "cube"},
                 "components": [
                    {"type": "zeph/foliage-wind", "version": 1},
                    {"type": "zeph/foliage-density", "version": 1,
                        "fields": {"near": 1.0, "far": 2.0, "far_density": 0.0}}
                 ]}
            ]}
        }]
    });
    let load = |manifest: &serde_json::Value| {
        Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
    };
    let project = load(&manifest)?;
    let mut scene = SceneRenderer::authored(&project, 0)?;
    let mut visible = Vec::new();
    let mut rest = None;
    for tick in [0, 250, 500] {
        let frame = scene.frame_at_current_pose(&project, extent, Duration::from_millis(tick))?;
        let mut batch = frame.visibility.unwrap();
        assert_eq!(batch.instance_count(), 1);
        assert!(batch.view.contains(&batch.instances()[0]));
        batch.select_camera(&mut visible);
        assert!(visible.is_empty());
        let slots = batch.resident_instances().unwrap();
        if let Some(old) = &rest {
            assert!(slots.same_motion_slots(old));
        } else {
            rest = Some(slots.clone());
        }
        batch.view = VisibilityView::with_eye(*batch.view.clip_from_world(), [0.0, 0.0, 0.0, 1.0])?;
        batch.select_camera(&mut visible);
        assert_eq!(visible, [0]);
    }
    assert!(
        scene
            .authored_pick_frame(extent)
            .unwrap()
            .pick([480.0, 300.0])
            .is_none()
    );
    let held = Duration::from_millis(750);
    let density_slots = scene
        .frame_at_current_pose(&project, extent, held)?
        .visibility
        .unwrap()
        .resident_instances()
        .unwrap()
        .clone();
    let caster_bounds = scene.authored_indexed.as_ref().unwrap().caster_bounds();
    let full = SettingsPatch {
        foliage_density: Some(FoliageDensityMode::Full),
        ..Default::default()
    };
    let full_settings = SettingsLayers {
        session: Some(&full),
        ..Default::default()
    }
    .effective();
    assert!(scene.supports_foliage_density());
    assert!(scene.apply_runtime_effects(full_settings));
    assert!(!scene.apply_runtime_effects(full_settings));
    let batch = scene
        .frame_at_current_pose(&project, extent, held)?
        .visibility
        .unwrap();
    batch.select_camera(&mut visible);
    assert_eq!(visible, [0]);
    let restored = batch.resident_instances().unwrap();
    assert!(!restored.has_camera_distances());
    assert!(!restored.same_allocation(&density_slots));
    assert!(!restored.same_motion_slots(&density_slots));
    assert_eq!(
        restored.as_slice()[0].center_half_size,
        density_slots.as_slice()[0].center_half_size
    );
    assert_eq!(
        scene.authored_indexed.as_ref().unwrap().caster_bounds(),
        caster_bounds
    );
    let next = held + Duration::from_millis(100);
    let moved = scene.frame_at_current_pose(&project, extent, next)?;
    moved.visibility.unwrap().select_camera(&mut visible);
    assert_eq!(visible, [0]);
    assert!(scene.apply_runtime_effects(SettingsLayers::default().effective()));
    let limited = scene
        .frame_at_current_pose(&project, extent, next)?
        .visibility
        .unwrap();
    limited.select_camera(&mut visible);
    assert!(visible.is_empty());

    let mut full_manifest = manifest.clone();
    full_manifest["settings"] = json!({"foliage_density":"full"});
    let full_project = load(&full_manifest)?;
    let mut full_scene = SceneRenderer::authored(&full_project, 0)?;
    full_scene
        .frame_at_current_pose(&full_project, extent, held)?
        .visibility
        .unwrap()
        .select_camera(&mut visible);
    assert_eq!(visible, [0]);
    assert!(full_scene.supports_foliage_density());

    let density = &mut manifest["scenes"][0]["geometry"]["entities"][0]["components"][1];
    density["fields"]["far_density"] = json!(1.0);
    let project = load(&manifest)?;
    let mut scene = SceneRenderer::authored(&project, 0)?;
    let frame = scene.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    frame.visibility.unwrap().select_camera(&mut visible);
    assert_eq!(visible, [0]);
    assert_eq!(
        scene
            .authored_pick_frame(extent)
            .unwrap()
            .pick([480.0, 300.0]),
        Some("grass")
    );
    manifest["scenes"][0]["geometry"]["entities"][0]["components"][1]["fields"]["far"] = json!(1.0);
    let error = load(&manifest).unwrap_err();
    assert!(format!("{error:#}").contains("near distance to be below the far distance"));
    Ok(())
}

#[test]
fn authored_foliage_reuses_paused_slots_and_keeps_caster_envelope() -> Result<()> {
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut manifest = json!({
        "version": 1, "title": "Meadow", "default_scene": "meadow", "scenes": [{
            "id": "meadow", "title": "Meadow", "background": [0,0,0], "hdr": {},
            "geometry": {"type": "entities", "entities": [
                {"id": "grass-a", "name": "A", "visual": {"type": "cube"},
                 "components": [{"type": "zeph/foliage-wind", "version": 1,
                                 "fields": {"x": 0.125, "z": -0.25, "frequency": 1.0}}]},
                {"id": "stone", "name": "Stone", "visual": {"type": "cube"},
                 "transform": {"scale": [0.5, 0.5, 0.5]}},
                {"id": "grass-b", "name": "B", "visual": {"type": "cube"},
                 "components": [{"type": "zeph/foliage-wind", "version": 1,
                                 "fields": {"x": 0.125, "z": -0.25, "frequency": 1.0}}]}
            ]}
        }]
    });
    let load = |manifest: &serde_json::Value| {
        Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
    };
    let project = load(&manifest)?;
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    let sample = |renderer: &mut SceneRenderer, elapsed| {
        let frame = renderer.frame_at_current_pose(&project, extent, elapsed)?;
        let visible = frame.visibility.unwrap();
        visible.validate()?;
        Ok::<_, anyhow::Error>(visible.resident_instances().unwrap().clone())
    };
    let rest = sample(&mut renderer, Duration::ZERO)?;
    assert_eq!(rest.group_ends(), [2, 3]);
    assert_eq!(rest.as_slice()[2].center_half_size, [0.0, 0.0, 0.0, 0.5]);
    assert_ne!(
        rest.as_slice()[0].center_half_size,
        rest.as_slice()[1].center_half_size
    );
    let batch = renderer.authored_indexed.as_ref().unwrap();
    let [min, max] = batch.caster_bounds();
    assert_eq!(min, Vec3::new(-1.125, -1.0, -1.25));
    assert_eq!(max, Vec3::new(1.125, 1.0, 1.25));

    let time = Duration::from_millis(250);
    let next = sample(&mut renderer, time)?;
    assert!(next.same_motion_slots(&rest));
    assert!(!next.same_allocation(&rest));
    assert!(next.same_allocation(&sample(&mut renderer, time)?));
    assert_ne!(
        next.as_slice()[0].center_half_size,
        rest.as_slice()[0].center_half_size
    );
    assert_eq!(
        next.as_slice()[2].center_half_size,
        rest.as_slice()[2].center_half_size
    );
    let mut reopened = SceneRenderer::authored(&project, 0)?;
    let repeated = sample(&mut reopened, time)?;
    for (a, b) in next.as_slice().iter().zip(repeated.as_slice()) {
        assert_eq!(a.center_half_size, b.center_half_size);
        let [x, y, z, half] = a.center_half_size;
        let center = Vec3::new(x, y, z);
        assert!((center - half).cmpge(min).all());
        assert!((center + half).cmple(max).all());
    }

    let scene = &mut manifest["scenes"][0];
    scene.as_object_mut().unwrap().remove("hdr");
    let error = load(&manifest).unwrap_err();
    assert!(
        error
            .chain()
            .any(|cause| cause.to_string().contains("foliage wind")),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn oversized_authored_world_stays_pickable_in_both_render_modes() -> Result<()> {
    let extent = Extent {
        width: 1920,
        height: 1080,
    };
    let entities: Vec<_> = (0..120)
        .map(|i| {
            json!({
                "id": format!("cube-{i}"),
                "name": format!("Cube {i}"),
                "visual": {"type": "cube"},
                "transform": {"translation": [i as f32 * 25.0, 0.0, 0.0]}
            })
        })
        .collect();
    let mut manifest = json!({
        "version": 1, "title": "Static world", "default_scene": "world",
        "scenes": [{
            "id": "world", "title": "World", "background": [0.02,0.03,0.05],
            "hdr": {"shadow_cascades": {}, "sun_direction": [0.0, 1.0, 0.0]},
            "geometry": {"type": "entities", "entities": entities}
        }]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let mut session = EditSession::read_manifest(bytes.as_slice())?;
    let project = session.project();
    let mut renderer = SceneRenderer::authored(project, 0)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(project, &mut textures, |_| Ok(slots.insert(())))?;
    renderer
        .frame(project, extent, Duration::ZERO)?
        .with_textures(&textures, None, |frame| {
            frame.validate()?;
            let lighting = frame.lighting.unwrap();
            assert_eq!(lighting.uniforms.sun[..3], [0.0, 1.0, 0.0]);
            assert!(
                lighting
                    .uniforms
                    .light_matrix
                    .iter()
                    .flatten()
                    .all(|value| value.is_finite())
            );
            let batch = frame.visibility.unwrap();
            assert_eq!(batch.instance_count(), 120);
            assert_eq!(batch.mesh().unwrap().index_count(), 36);
            assert!(batch.mesh().unwrap().wide_indices().is_some());
            assert_eq!(
                batch
                    .instances()
                    .iter()
                    .filter(|instance| batch.view.contains(instance))
                    .count(),
                1
            );
            assert!(frame.vertices.is_empty());
            Ok(())
        })?;
    assert_eq!(
        renderer
            .authored_pick_frame(extent)
            .unwrap()
            .pick([960.0, 540.0]),
        Some("cube-0")
    );
    let before = session.revision();
    assert!(
        session
            .execute(EditCommand::SetEntityHdr {
                scene: "world".into(),
                hdr: Some(Box::new(crate::HdrSettings {
                    sun_direction: Some([0.0; 3]),
                    ..Default::default()
                })),
            })
            .is_err()
    );
    assert_eq!(session.revision(), before);
    assert!(session.project().scenes[0].hdr().is_some());
    session.execute(EditCommand::SetEntityHdr {
        scene: "world".into(),
        hdr: None,
    })?;
    let project = session.project();
    let mut renderer = SceneRenderer::authored(project, 0)?;
    renderer
        .frame(project, extent, Duration::ZERO)?
        .with_textures(&textures, None, |frame| {
            frame.validate()?;
            assert!(frame.lighting.is_none());
            assert_eq!(frame.visibility.unwrap().instance_count(), 120);
            Ok(())
        })?;
    assert_eq!(
        renderer
            .authored_pick_frame(extent)
            .unwrap()
            .pick([960.0, 540.0]),
        Some("cube-0")
    );
    manifest["scenes"][0]["hdr"] = json!({"sun_direction": [0.0, 0.0, 0.0]});
    let bytes = serde_json::to_vec(&manifest)?;
    assert!(Project::read_manifest(bytes.as_slice()).is_err());
    Ok(())
}
