use std::{path::Path, time::Duration};

use anyhow::{Context, Result};

use crate::{EditorCamera, HdrSettings, NavigationCell, NavigationCommand, Project, SceneRenderer};

use super::*;

const SIZE: Extent = Extent {
    width: 960,
    height: 600,
};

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

fn sample(
    renderer: &mut SceneRenderer,
    project: &Project,
    history: &mut MotionHistory,
    time: u64,
    camera: Option<&EditorCamera>,
) -> Result<(bool, Vec<MotionVertex>, Vec<MotionVertex>)> {
    let (frame, motion) = renderer.frame_at_current_pose_with_motion(
        project,
        SIZE,
        Duration::from_millis(time),
        camera,
        history,
    )?;
    let motion = motion.context("missing HDR motion sample")?;
    assert!(motion.vertices.is_empty() && !motion.diagnostic_compatible);
    let hdr = motion.hdr.context("expected separate HDR motion streams")?;
    assert_eq!(hdr.flat.len(), frame.lighting.unwrap().vertices.len());
    assert_eq!(hdr.materials.len(), frame.material_details.len());
    for (position, motion) in frame
        .projected_positions()
        .zip(hdr.flat.iter().chain(hdr.materials))
    {
        assert_eq!(motion.current_clip, position);
    }
    Ok((motion.continuous, hdr.flat.to_vec(), hdr.materials.to_vec()))
}

fn assert_seed(vertices: &[MotionVertex]) {
    assert!(!vertices.is_empty());
    assert!(vertices.iter().all(|vertex| {
        vertex.history_valid == 0 && vertex.previous_clip == vertex.current_clip
    }));
}

#[test]
fn hdr_authored_rebuild_tracks_a_reordered_reflected_mesh_by_source_corner() -> Result<()> {
    let mut project = showcase()?;
    let index = project.scene_index(Some("gltf-surface-sidedness"))?;
    project.scenes[index].hdr = Some(Box::<HdrSettings>::default());
    let mut original = SceneRenderer::authored(&project, index)?;
    let mut history = MotionHistory::default();
    let mut camera = EditorCamera::for_scene(&project.scenes[index]);
    let (continuous, flat, seed) = sample(&mut original, &project, &mut history, 0, Some(&camera))?;
    assert!(!continuous && flat.is_empty());
    let original_id = authored_id(&original, "mirrored-front");
    let old_range = history.pending.hdr.instances[&original_id]
        .materials
        .clone();
    assert_seed(&seed);
    history.commit();

    let mut entities = project.scenes[index].entities().unwrap().clone();
    entities.entities.retain(|entity| entity.id != "front");
    for entity in &mut entities.entities {
        if entity.id == "mirrored-front" {
            entity.transform.scale[1] *= -1.0;
            entity.transform.translation[1] += 0.3;
        } else if entity.id == "back" {
            entity.visual = Some(crate::EntityVisual::Cube);
        }
    }
    let mut rebuilt = SceneRenderer::preview_entities(&project, index, &entities)?;
    original.remap_authored_motion_history(&rebuilt, &mut history);
    camera.orbit(0.35, 0.11)?;
    let (continuous, flat, edited) =
        sample(&mut rebuilt, &project, &mut history, 0, Some(&camera))?;
    assert!(continuous);
    let new_id = authored_id(&rebuilt, "mirrored-front");
    assert_ne!(new_id, original_id);
    let new_range = history.pending.hdr.instances[&new_id].materials.clone();
    assert_ne!(new_range.start, old_range.start);
    assert_eq!(new_range.len(), old_range.len());
    assert_seed(&flat);
    for (current, old) in edited[new_range]
        .as_chunks::<3>()
        .0
        .iter()
        .zip(seed[old_range].as_chunks::<3>().0)
    {
        for (corner, old) in current.iter().zip([old[0], old[2], old[1]]) {
            assert_eq!(corner.history_valid, 1);
            assert_eq!(corner.previous_clip, old.current_clip);
            assert_ne!(corner.current_clip, old.current_clip);
        }
    }
    Ok(())
}

#[test]
fn hdr_authored_material_tracks_the_previous_clip_after_an_edit() -> Result<()> {
    let project = showcase()?;
    let index = project.scene_index(Some("hdr-entity-workshop"))?;
    let mut original = SceneRenderer::authored(&project, index)?;
    let mut history = MotionHistory::default();
    let (_, _, previous) = sample(&mut original, &project, &mut history, 0, None)?;
    let range = history.pending.hdr.instances[&authored_id(&original, "beacon")]
        .materials
        .clone();
    assert_seed(&previous[range.clone()]);
    history.commit();

    let mut entities = project.scenes[index].entities().unwrap().clone();
    entities
        .entities
        .iter_mut()
        .find(|entity| entity.id == "beacon")
        .unwrap()
        .transform
        .translation[0] += 0.3;
    let mut edited = SceneRenderer::preview_entities(&project, index, &entities)?;
    original.remap_authored_motion_history(&edited, &mut history);
    let (continuous, _, current) = sample(&mut edited, &project, &mut history, 0, None)?;
    assert!(continuous);
    for (old, new) in previous[range.clone()].iter().zip(&current[range]) {
        assert_eq!(new.history_valid, 1);
        assert_eq!(new.previous_clip, old.current_clip);
        assert_ne!(new.current_clip, old.current_clip);
    }
    Ok(())
}

#[test]
fn hdr_skin_motion_uses_the_committed_pose_in_both_vertex_streams() -> Result<()> {
    let mut project = showcase()?;
    let legacy = project.scene_index(Some("signal-arm"))?;
    project.scenes[legacy].hdr = Some(Box::<HdrSettings>::default());
    for (index, textured) in [
        (legacy, false),
        (project.scene_index(Some("hdr-signal-arm"))?, true),
    ] {
        let mut renderer = SceneRenderer::authored(&project, index)?;
        let mut history = MotionHistory::default();
        let (continuous, flat, materials) = sample(&mut renderer, &project, &mut history, 0, None)?;
        assert!(!continuous);
        assert_eq!(flat.is_empty(), textured);
        assert_ne!(materials.is_empty(), textured);
        let seed = if textured { materials } else { flat };
        assert_seed(&seed);
        history.commit();
        for time in [100, 200] {
            let (continuous, flat, materials) =
                sample(&mut renderer, &project, &mut history, time, None)?;
            assert!(continuous);
            let posed = if textured { materials } else { flat };
            assert_eq!(posed.len(), seed.len());
            assert!(
                posed
                    .iter()
                    .any(|vertex| vertex.previous_clip != vertex.current_clip)
            );
            for (current, previous) in posed.iter().zip(&seed) {
                assert_eq!(current.history_valid, 1);
                assert_eq!(current.previous_clip, previous.current_clip);
            }
        }
        history.invalidate();
        let (continuous, flat, materials) =
            sample(&mut renderer, &project, &mut history, 300, None)?;
        assert!(!continuous);
        assert_seed(if textured { &materials } else { &flat });
    }
    Ok(())
}

#[test]
fn hdr_navigation_tracks_moving_units_with_guides_and_hud_present() -> Result<()> {
    let project = showcase()?;
    let index = project.scene_index(Some("navigation-course"))?;
    let mut renderer = SceneRenderer::new(&project, index)?;
    let mut history = MotionHistory::default();
    renderer.navigation_command(NavigationCommand::Select {
        units: vec!["unit-one".into()],
        additive: false,
    })?;
    let (_, seed, _) = sample(&mut renderer, &project, &mut history, 0, None)?;
    history.commit();

    renderer.navigation_command(NavigationCommand::Move {
        destination: NavigationCell { x: 1, z: 2 },
        queued: false,
    })?;
    for _ in 0..8 {
        renderer.apply_input(&Default::default())?;
    }
    let elapsed = Duration::from_millis(133);
    let (frame, motion) =
        renderer.frame_at_current_pose_with_motion(&project, SIZE, elapsed, None, &mut history)?;
    let motion = motion.context("missing gameplay motion")?;
    let hdr = motion.hdr.context("expected HDR gameplay motion")?;
    assert!(motion.continuous);
    assert!(hdr.materials.is_empty());
    assert!(frame.guide_end.unwrap() > 0);
    assert!(frame.vertices.len() > frame.guide_end.unwrap() as usize);
    assert_eq!(hdr.flat.len(), seed.len());
    assert!(
        hdr.flat
            .iter()
            .any(|vertex| vertex.previous_clip != vertex.current_clip)
    );
    for (current, old) in hdr.flat.iter().zip(seed) {
        assert_eq!(current.history_valid, 1);
        assert_eq!(current.previous_clip, old.current_clip);
    }
    let extracted = frame.projected_positions().collect::<Vec<_>>();
    let ordinary = renderer.frame_at_current_pose(&project, SIZE, elapsed)?;
    assert_eq!(
        extracted,
        ordinary.projected_positions().collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn absent_hdr_corners_seed_only_the_affected_triangle() {
    let point = |index: usize| Vec4::new(index as f32, 0.0, 0.5, 1.0);
    let previous_corners = [0, 2, 1, 6, 8, 7, 9, 10, 11];
    let previous = previous_corners.map(|index| MotionVertex {
        current_clip: point(index).to_array(),
        ..Default::default()
    });
    // The second triangle is new; the third triangle has an unmatched corner.
    let corners = [0, 1, 2, 3, 4, 5, 6, 7, 99, 9, 10, 11];
    let vertices = corners.map(|index| point(index) + Vec4::Y);
    let mut output = Vec::new();
    append_triangles(
        &mut output,
        Mat4::IDENTITY,
        &vertices,
        |vertex| *vertex,
        &corners,
        Some((&previous, &previous_corners)),
    );
    for (motion, corner) in output[..3]
        .iter()
        .zip(&corners[..3])
        .chain(output[9..].iter().zip(&corners[9..]))
    {
        assert_eq!(motion.history_valid, 1);
        assert_eq!(motion.previous_clip, point(*corner).to_array());
    }
    assert_seed(&output[3..9]);
}
