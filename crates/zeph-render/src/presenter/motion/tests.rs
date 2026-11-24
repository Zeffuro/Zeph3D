use std::{path::Path, time::Duration};

use anyhow::{Context, Result};
use glam::Vec3;
use zeph_rhi::{DrawTexture, Frame, TextureSlots};
use zeph_scene::LocalTransform;

use crate::{
    EditorCamera, EditorProjection, Project, SceneRenderer, SceneTextureCache,
    geometry::CUBE_VERTICES,
};

use super::*;

const SIZE: Extent = Extent {
    width: 960,
    height: 600,
};

fn sample(
    renderer: &mut SceneRenderer,
    project: &Project,
    history: &mut MotionHistory,
    extent: Extent,
    time: u64,
    camera: Option<&EditorCamera>,
) -> Result<(bool, Vec<MotionVertex>)> {
    let (frame, motion) = renderer.frame_at_current_pose_with_motion(
        project,
        extent,
        Duration::from_millis(time),
        camera,
        history,
    )?;
    let motion = motion.context("expected motion for a standard raster frame")?;
    assert!(motion.hdr.is_none());
    assert_eq!(frame.vertices.len(), motion.vertices.len());
    for (scene, motion) in frame.vertices.iter().zip(motion.vertices) {
        assert_eq!(scene.clip_position, motion.current_clip);
    }
    Ok((motion.continuous, motion.vertices.to_vec()))
}

fn assert_seed(vertices: &[MotionVertex]) {
    assert!(vertices.iter().all(|vertex| {
        vertex.history_valid == 0 && vertex.previous_clip == vertex.current_clip
    }));
}

fn assert_previous(current: &[MotionVertex], old: &[MotionVertex]) {
    assert_eq!(current.len(), old.len());
    for (current, old) in current.iter().zip(old) {
        assert_eq!(current.history_valid, 1);
        assert_eq!(current.previous_clip, old.current_clip);
    }
}

fn showcase() -> Result<Project> {
    Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))
}

fn authored_id(renderer: &SceneRenderer, name: &str) -> EntityId {
    renderer
        .authored_geometry
        .as_ref()
        .unwrap()
        .entities()
        .find_map(|(id, entity)| (entity == name).then_some(id))
        .unwrap()
}

#[test]
fn hierarchy_motion_uses_only_committed_samples_from_its_own_view() -> Result<()> {
    let project = Project::read_manifest(
        include_bytes!("../../../../../projects/showcase/project.json").as_slice(),
    )?;
    let index = project.scene_index(Some("hierarchy"))?;
    let mut renderer = SceneRenderer::new(&project, index)?;
    let mut history = MotionHistory::default();
    let (continuous, seed) = sample(&mut renderer, &project, &mut history, SIZE, 0, None)?;
    assert!(!continuous);
    assert_seed(&seed);
    history.commit();

    let (continuous, spun) = sample(&mut renderer, &project, &mut history, SIZE, 100, None)?;
    assert!(continuous);
    assert_previous(&spun, &seed);
    for child in spun.as_chunks::<CUBE_VERTICES>().0 {
        assert!(
            child
                .iter()
                .any(|vertex| vertex.previous_clip != vertex.current_clip)
        );
    }
    history.commit();

    let mut editor_camera = EditorCamera::for_scene(&project.scenes[index]);
    editor_camera.orbit(0.35, 0.21)?;
    let camera = Some(&editor_camera);
    let mut other_view = MotionHistory::default();
    let (continuous, other_seed) =
        sample(&mut renderer, &project, &mut other_view, SIZE, 100, camera)?;
    assert!(!continuous);
    assert_seed(&other_seed);
    let (continuous, orbited) = sample(&mut renderer, &project, &mut history, SIZE, 100, camera)?;
    assert!(continuous);
    assert_previous(&orbited, &spun);
    assert_ne!(orbited[0].current_clip, spun[0].current_clip);
    let (_, next) = sample(&mut renderer, &project, &mut history, SIZE, 200, camera)?;
    assert_previous(&next, &spun);

    let other_extent = Extent { width: 800, ..SIZE };
    let (continuous, unsubmitted) = sample(
        &mut renderer,
        &project,
        &mut history,
        other_extent,
        200,
        camera,
    )?;
    assert!(!continuous);
    assert_seed(&unsubmitted);
    let (continuous, same_view) = sample(&mut renderer, &project, &mut history, SIZE, 200, camera)?;
    assert!(continuous);
    assert_previous(&same_view, &spun);

    let foreign_geometry = renderer.runtime.as_mut().unwrap().spawn(
        None,
        LocalTransform::default(),
        None,
        Some(Visual::Mesh(u32::MAX)),
    )?;
    let failed = renderer.frame_at_current_pose_with_motion(
        &project,
        SIZE,
        Duration::from_millis(300),
        camera,
        &mut history,
    );
    assert!(matches!(failed, Err(error) if error.to_string() == "missing cooked mesh"));
    history.commit();
    renderer
        .runtime
        .as_mut()
        .unwrap()
        .set_subtree_visible(foreign_geometry, false)?;
    let (continuous, recovered) = sample(&mut renderer, &project, &mut history, SIZE, 300, camera)?;
    assert!(continuous);
    assert_previous(&recovered, &spun);
    history.commit();

    let resized = Extent { width: 800, ..SIZE };
    let (continuous, resized_seed) =
        sample(&mut renderer, &project, &mut history, resized, 300, camera)?;
    assert!(!continuous);
    assert_seed(&resized_seed);
    history.commit();

    editor_camera.set_projection(EditorProjection::Orthographic)?;
    let camera = Some(&editor_camera);
    let (continuous, projection_seed) =
        sample(&mut renderer, &project, &mut history, resized, 300, camera)?;
    assert!(!continuous);
    assert_seed(&projection_seed);
    history.commit();

    history.invalidate();
    let (continuous, cut_seed) =
        sample(&mut renderer, &project, &mut history, resized, 300, camera)?;
    assert!(!continuous);
    assert_seed(&cut_seed);
    Ok(())
}

#[test]
fn authored_motion_survives_a_draw_order_shift_and_seeds_a_reappearing_child() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
          "version":1,"title":"Motion","default_scene":"assembly",
          "scenes":[{"id":"assembly","title":"Assembly","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
              {"id":"root","name":"Root"},
              {"id":"first","name":"First","parent":"root","visual":{"type":"cube"},
               "transform":{"translation":[-1,0,0]}},
              {"id":"second","name":"Second","parent":"root","visual":{"type":"cube"},
               "transform":{"translation":[1,0,0]}}
            ]}}]
        }"#
        .as_slice(),
    )?;
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    let mut history = MotionHistory::default();
    let (_, seed) = sample(&mut renderer, &project, &mut history, SIZE, 0, None)?;
    assert_eq!(seed.len(), 2 * CUBE_VERTICES);
    history.commit();

    let runtime = renderer.runtime.as_mut().unwrap();
    let first = runtime.with_render_world(|world| world.instances()[0].entity);
    runtime.set_subtree_visible(first, false)?;
    let (continuous, surviving) = sample(&mut renderer, &project, &mut history, SIZE, 0, None)?;
    assert!(continuous);
    assert_previous(&surviving, &seed[CUBE_VERTICES..]);
    history.commit();

    let runtime = renderer.runtime.as_mut().unwrap();
    runtime.set_subtree_visible(first, true)?;
    runtime.set_visual_offset(first, Vec3::Y)?;
    let (continuous, restored) = sample(&mut renderer, &project, &mut history, SIZE, 0, None)?;
    assert!(continuous);
    assert_seed(&restored[..CUBE_VERTICES]);
    assert_ne!(restored[0].current_clip, seed[0].current_clip);
    assert_previous(&restored[CUBE_VERTICES..], &surviving);
    Ok(())
}

#[test]
fn authored_rebuild_preserves_surviving_draws_by_name_and_rejects_replaced_visuals() -> Result<()> {
    let project = showcase()?;
    let index = project.scene_index(Some("entity-workshop"))?;
    let mut entities = project.scenes[index].entities().unwrap().clone();
    let mut original = SceneRenderer::authored(&project, index)?;
    let mut history = MotionHistory::default();
    let (_, seed) = sample(&mut original, &project, &mut history, SIZE, 0, None)?;
    let left_marker = authored_id(&original, "left-marker");
    let old_left = history.pending.instances[&left_marker].range.clone();
    history.commit();

    let visual = entities
        .entities
        .iter()
        .find(|entity| entity.id == "beacon")
        .unwrap()
        .visual
        .clone();
    entities.entities.retain(|entity| entity.id != "beacon");
    for entity in &mut entities.entities {
        if entity.id == "assembly" {
            entity.transform.translation[1] += 0.5;
        } else if entity.id == "right-marker" {
            entity.visual = visual.clone();
        }
    }
    let mut added = entities
        .entities
        .iter()
        .find(|entity| entity.id == "left-marker")
        .unwrap()
        .clone();
    added.id = "new-marker".into();
    entities.entities.push(added);
    let mut rebuilt = SceneRenderer::preview_entities(&project, index, &entities)?;
    original.remap_authored_motion_history(&rebuilt, &mut history);

    let (continuous, edited) = sample(&mut rebuilt, &project, &mut history, SIZE, 0, None)?;
    assert!(continuous);
    let rebuilt_left = authored_id(&rebuilt, "left-marker");
    assert_ne!(rebuilt_left, left_marker);
    let span = |name| {
        history.pending.instances[&authored_id(&rebuilt, name)]
            .range
            .clone()
    };
    let moved = &edited[span("left-marker")];
    let old = &seed[old_left];
    assert_previous(moved, old);
    assert_ne!(moved[0].current_clip, old[0].current_clip);
    assert_seed(&edited[span("right-marker")]);
    assert_seed(&edited[span("new-marker")]);
    history.commit();

    let reloaded_project = showcase()?;
    let mut reloaded = SceneRenderer::authored(&reloaded_project, index)?;
    rebuilt.remap_authored_motion_history(&reloaded, &mut history);
    let (continuous, reloaded_seed) = sample(
        &mut reloaded,
        &reloaded_project,
        &mut history,
        SIZE,
        0,
        None,
    )?;
    assert!(!continuous);
    assert_seed(&reloaded_seed);
    Ok(())
}

#[test]
fn cooked_sided_faces_keep_source_corners_through_cull_and_reflection() -> Result<()> {
    let project = showcase()?;
    let index = project.scene_index(Some("gltf-surface-sidedness"))?;
    let mut renderer = SceneRenderer::authored(&project, index)?;
    let mut history = MotionHistory::default();
    let mut camera = EditorCamera::for_scene(&project.scenes[index]);
    let (_, seed) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    let spans = |history: &MotionHistory, name| {
        history.pending.instances[&authored_id(&renderer, name)]
            .range
            .clone()
    };
    let ids = ["front", "mirrored-front"].map(|name| authored_id(&renderer, name));
    let initial = ["front", "mirrored-front"].map(|name| spans(&history, name));
    const PRIMITIVE: usize = 18;
    assert!(initial.iter().all(|span| span.len() == 4 * PRIMITIVE));
    history.commit();

    camera.orbit(std::f32::consts::PI, 0.0)?;
    let (continuous, turned) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(continuous);
    let back = ids.map(|id| history.pending.instances[&id].range.clone());
    for (two_sided, initial) in back.iter().zip(&initial) {
        let visible = turned[two_sided.clone()].as_chunks::<PRIMITIVE>().0;
        assert_eq!(visible.len(), 2);
        let original = seed[initial.clone()].as_chunks::<PRIMITIVE>().0;
        assert_previous(&visible[0], &original[1]);
        assert_previous(&visible[1], &original[3]);
    }
    history.commit();

    camera.orbit(std::f32::consts::PI, 0.0)?;
    let (_, restored) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    for (id, two_sided) in ids.into_iter().zip(back) {
        let current = history.pending.instances[&id].range.clone();
        let current = restored[current].as_chunks::<PRIMITIVE>().0;
        assert_eq!(current.len(), 4);
        let previous = turned[two_sided].as_chunks::<PRIMITIVE>().0;
        assert_seed(&current[0]);
        assert_previous(&current[1], &previous[0]);
        assert_seed(&current[2]);
        assert_previous(&current[3], &previous[1]);
    }
    Ok(())
}

#[test]
fn authored_material_motion_survives_slot_changes_and_seeds_material_replacement() -> Result<()> {
    let project = showcase()?;
    let index = project.scene_index(Some("material-transparency"))?;
    let mut entities = project.scenes[index].entities().unwrap().clone();
    let mut original = SceneRenderer::authored(&project, index)?;
    let mut history = MotionHistory::default();
    let (_, seed) = sample(&mut original, &project, &mut history, SIZE, 0, None)?;
    let grille = authored_id(&original, "alpha-front-grille");
    let old_span = history.pending.instances[&grille].range.clone();
    history.commit();

    entities
        .entities
        .retain(|entity| entity.id != "alpha-back-blue");
    let glass = entities
        .entities
        .iter_mut()
        .find(|entity| entity.id == "alpha-front-cyan")
        .unwrap();
    let Some(crate::EntityVisual::Mesh { material, .. }) = &mut glass.visual else {
        anyhow::bail!("missing authored glass fixture");
    };
    *material = Some("alpha-amber-glass".into());
    let mut rebuilt = SceneRenderer::preview_entities(&project, index, &entities)?;
    original.remap_authored_motion_history(&rebuilt, &mut history);
    let (continuous, edited) = sample(&mut rebuilt, &project, &mut history, SIZE, 0, None)?;
    assert!(continuous);
    let span = |name| {
        history.pending.instances[&authored_id(&rebuilt, name)]
            .range
            .clone()
    };
    assert_previous(&edited[span("alpha-front-grille")], &seed[old_span]);
    assert_seed(&edited[span("alpha-front-cyan")]);
    Ok(())
}

#[test]
fn cooked_material_and_skin_motion_match_ordinary_raster_submission() -> Result<()> {
    let project = showcase()?;
    let mut handles = TextureSlots::default();
    let mut cache = SceneTextureCache::default();
    for (scene, diagnostic, mixed_uvs, animated) in [
        ("imported-gltf-materials", false, false, false),
        ("gltf-mixed-uvs", false, true, false),
        ("material-transparency", false, false, false),
        ("gltf-signal-arm", true, false, true),
        ("textured-signal-arm", false, true, true),
    ] {
        let index = project.scene_index(Some(scene))?;
        let mut renderer = SceneRenderer::new(&project, index)?;
        let mut ordinary = SceneRenderer::new(&project, index)?;
        let mut history = MotionHistory::default();
        renderer.prepare_textures(&project, &mut cache, |_| Ok(handles.insert(())))?;
        let (frame, motion) = renderer.frame_at_current_pose_with_motion(
            &project,
            SIZE,
            Duration::ZERO,
            None,
            &mut history,
        )?;
        let motion = motion.context(scene)?;
        assert!(!motion.continuous);
        assert_eq!(motion.diagnostic_compatible, diagnostic, "{scene}");
        assert_seed(motion.vertices);
        let seed = motion.vertices.to_vec();
        for (vertex, motion) in frame.vertices.iter().zip(&seed) {
            assert_eq!(vertex.clip_position, motion.current_clip, "{scene}");
        }
        let seed_corners = history.pending.corners.0.clone();
        history.commit();
        let mut equality = |time| -> Result<()> {
            let (frame, motion) = renderer.frame_at_current_pose_with_motion(
                &project,
                SIZE,
                time,
                None,
                &mut history,
            )?;
            let motion = motion.context(scene)?;
            assert!(motion.continuous);
            assert_eq!(motion.diagnostic_compatible, diagnostic, "{scene}");
            let current = motion.vertices.to_vec();
            if animated && !time.is_zero() {
                assert!(
                    motion
                        .vertices
                        .iter()
                        .any(|vertex| vertex.previous_clip != vertex.current_clip)
                );
            }
            let expected = ordinary.frame_at_current_pose(&project, SIZE, time)?;
            frame.with_textures(&cache, None, |frame| {
                expected.with_textures(&cache, None, |expected| {
                    for (vertex, motion) in frame.vertices.iter().zip(motion.vertices) {
                        assert_eq!(vertex.clip_position, motion.current_clip, "{scene}");
                    }
                    assert_raster_submission(&frame, &expected, mixed_uvs, diagnostic);
                    Ok(())
                })
            })?;
            if animated && !seed_corners.is_empty() {
                let current_corners = &history.pending.corners.0;
                assert_eq!(current.len(), current_corners.len(), "{scene}");
                let mut revealed = false;
                for (vertex, corner) in current.iter().zip(current_corners) {
                    if let Ok(index) = seed_corners.binary_search(corner) {
                        assert_previous(std::slice::from_ref(vertex), &seed[index..index + 1]);
                    } else {
                        revealed = true;
                        assert_seed(std::slice::from_ref(vertex));
                    }
                }
                if scene == "gltf-signal-arm" && !time.is_zero() {
                    assert!(
                        revealed,
                        "the submitted pose should reveal previously culled faces"
                    );
                }
            } else {
                assert_previous(&current, &seed);
            }
            Ok(())
        };
        equality(Duration::ZERO)?;
        equality(Duration::from_millis(100))?;
    }
    Ok(())
}

fn assert_raster_submission(
    frame: &Frame<'_>,
    expected: &Frame<'_>,
    mixed_uvs: bool,
    diagnostic: bool,
) {
    frame.validate().unwrap();
    assert_eq!(frame.vertices.len(), expected.vertices.len());
    for (vertex, expected) in frame.vertices.iter().zip(expected.vertices) {
        assert_eq!(vertex.clip_position, expected.clip_position);
        assert_eq!(vertex.color, expected.color);
        assert_eq!(vertex.uv, expected.uv);
        assert_eq!(vertex.normal_roughness, expected.normal_roughness);
        assert_eq!(vertex.view_metallic, expected.view_metallic);
    }
    assert_eq!(
        frame.material_details.len(),
        expected.material_details.len()
    );
    for (vertex, expected) in frame.material_details.iter().zip(expected.material_details) {
        assert_eq!(vertex.tangent, expected.tangent);
        assert_eq!(vertex.emissive_occlusion, expected.emissive_occlusion);
        assert_eq!(vertex.normal_scale, expected.normal_scale);
        assert_eq!(vertex.alpha_cutoff, expected.alpha_cutoff);
    }
    assert_eq!(frame.material_uvs.len(), expected.material_uvs.len());
    assert_eq!(!frame.material_uvs.is_empty(), mixed_uvs);
    for (vertex, expected) in frame.material_uvs.iter().zip(expected.material_uvs) {
        assert_eq!(vertex.metallic_roughness, expected.metallic_roughness);
        assert_eq!(vertex.normal, expected.normal);
        assert_eq!(vertex.occlusion, expected.occlusion);
        assert_eq!(vertex.emissive, expected.emissive);
    }
    assert_eq!(frame.draws.len(), expected.draws.len());
    for (draw, expected) in frame.draws.iter().zip(expected.draws) {
        assert_eq!(draw.first_vertex, expected.first_vertex);
        assert_eq!(draw.vertex_count, expected.vertex_count);
        assert_eq!(draw.texture, expected.texture);
        assert_eq!(draw.alpha, expected.alpha);
    }
    if diagnostic {
        assert!(
            frame
                .draws
                .iter()
                .all(|draw| draw.texture.is_none() && draw.alpha == AlphaMode::Opaque)
        );
    } else {
        for alpha in [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Blend] {
            assert!(frame.draws.iter().any(|draw| draw.alpha == alpha));
        }
        assert!(
            frame
                .draws
                .iter()
                .any(|draw| matches!(draw.texture, Some(DrawTexture::DetailedMaterial { .. })))
        );
    }
}

#[test]
fn unsupported_motion_requests_return_the_ordinary_frame_and_invalidate_history() -> Result<()> {
    let project = showcase()?;
    let mut cube = SceneRenderer::new(&project, project.scene_index(Some("cube"))?)?;
    let mut history = MotionHistory::default();
    for scene in [
        "hdr-lighting",
        "visibility-grid",
        "checker",
        "hybrid",
        "runtime-ui",
        "particle-foundry",
    ] {
        sample(&mut cube, &project, &mut history, SIZE, 0, None)?;
        history.commit();
        let index = project.scene_index(Some(scene))?;
        let mut renderer = SceneRenderer::new(&project, index)?;
        let mut ordinary = SceneRenderer::new(&project, index)?;
        let (frame, motion) = renderer.frame_at_current_pose_with_motion(
            &project,
            SIZE,
            Duration::ZERO,
            None,
            &mut history,
        )?;
        assert!(motion.is_none(), "{scene}");
        let expected = ordinary.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        assert_eq!(frame.clear, expected.clear, "{scene}");
        assert_eq!(
            frame.projected_positions().collect::<Vec<_>>(),
            expected.projected_positions().collect::<Vec<_>>(),
            "{scene}"
        );
        let (continuous, seed) = sample(&mut cube, &project, &mut history, SIZE, 0, None)?;
        assert!(!continuous, "{scene}");
        assert_seed(&seed);
    }
    Ok(())
}
