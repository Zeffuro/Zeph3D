use std::{fs, path::Path, time::Duration};

use glam::Vec3;
use zeph_input::{Control, Device, DeviceKind, Event, Key, Router};
use zeph_rhi::Extent;

use crate::{
    EntityVisual, HdrSettings, MotionHistory, SceneRenderer,
    editing::{EditCommand, EditSession},
};

use super::*;

const COURSE: &str = "root-motion-course";
const TURN: &str = "root-turn-workshop";
const AVATAR: &str = "avatar";
const EXTENT: Extent = Extent {
    width: 640,
    height: 400,
};

fn showcase() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
}

fn key_event(key: Key, pressed: bool) -> Event {
    Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 0,
        },
        control: Control::Keyboard(key),
        pressed,
        modifiers: Default::default(),
    }
}

#[test]
fn avatar_binding_guards_edits_and_survives_reload() -> Result<()> {
    let path = showcase();
    let mut edit = EditSession::load(&path)?;
    let index = edit.project().scene_index(Some(COURSE))?;
    let original = edit.project().scenes[index].character().unwrap().clone();
    let mut draft = original.clone();
    draft.root_motion.as_mut().unwrap().avatar = Some("wall".into());
    for rejected in [
        EditCommand::SetCharacter {
            scene: COURSE.into(),
            character: Some(Box::new(draft.clone())),
        },
        EditCommand::SetEntityVisual {
            scene: COURSE.into(),
            entity: AVATAR.into(),
            visual: Some(EntityVisual::Cube),
        },
        EditCommand::DeleteEntity {
            scene: COURSE.into(),
            entity: AVATAR.into(),
        },
    ] {
        assert!(edit.execute(rejected).is_err());
        assert_eq!(edit.revision(), 0);
    }
    draft.root_motion.as_mut().unwrap().avatar = None;
    edit.execute(EditCommand::SetCharacter {
        scene: COURSE.into(),
        character: Some(Box::new(draft.clone())),
    })?;
    let project = Project::read_with_assets(&path, edit.manifest_json()?.as_slice())?;
    assert_eq!(project.scenes[index].character(), Some(&draft));
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.project().scenes[index].character(), Some(&original));
    edit.execute(EditCommand::Redo {})?;
    assert_eq!(edit.project().scenes[index].character(), Some(&draft));
    Ok(())
}

#[test]
fn avatar_vertex_budget_rejects_overfull_projects_and_edits() -> Result<()> {
    let path = showcase();
    let showcase: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join("project.json"))?)?;
    let course = showcase["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|scene| scene["id"] == COURSE)
        .unwrap();
    let mut manifest = serde_json::json!({"version": 1, "title": "Avatar budget", "default_scene": COURSE, "scenes": [course]});
    let scene = manifest["scenes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|scene| scene["id"] == COURSE)
        .unwrap();
    let entities = scene["geometry"]["entities"].as_array_mut().unwrap();
    for i in 0..110 {
        entities.push(serde_json::json!({"id": format!("cube-{i}"), "name": "Cube", "visual": {"type": "cube"}}));
    }
    let character = serde_json::from_value(scene["geometry"]["character"].clone())?;
    let error = Project::read_with_assets(&path, serde_json::to_vec(&manifest)?.as_slice())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("vertex submission limit"));

    let scene = manifest["scenes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|scene| scene["id"] == COURSE)
        .unwrap();
    scene["geometry"]["character"]["root_motion"] = serde_json::Value::Null;
    let mut edit = EditSession::load(&path)?;
    edit.restore_manifest(&path, serde_json::to_vec(&manifest)?.as_slice())?;
    let asset = zeph_asset::AssetId::parse("anim/root-stride")?;
    assert!(edit.project().animation_asset(&asset).is_none());
    let before = edit.revision();
    let error = edit
        .execute(EditCommand::SetCharacter {
            scene: COURSE.into(),
            character: Some(character),
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("vertex submission limit"));
    assert_eq!(edit.revision(), before);
    assert!(edit.project().animation_asset(&asset).is_none());
    Ok(())
}

#[test]
fn blocked_capsule_keeps_avatar_root_anchored_as_its_legs_move() -> Result<()> {
    let mut edit = EditSession::load(&showcase())?;
    edit.execute(EditCommand::SetEntityHdr {
        scene: COURSE.into(),
        hdr: Some(Box::new(HdrSettings::default())),
    })?;
    let project = edit.project();
    let index = project.scene_index(Some(COURSE))?;
    let asset = project
        .animation_asset(project.scenes[index].root_motion_asset().unwrap())
        .unwrap();
    let first_limb_corner = asset
        .indices()
        .iter()
        .position(|&i| asset.vertices()[i as usize].joints[0] != 0)
        .unwrap();
    let mut renderer = SceneRenderer::new(project, index)?;
    let mut input = Router::new(project.input_map())?;
    input.event(key_event(Key::W, true))?;
    let mut history = MotionHistory::default();
    let mut elapsed = Duration::ZERO;
    let mut sample = |ticks, renderer: &mut SceneRenderer, input: &mut Router| -> Result<_> {
        for _ in 0..ticks {
            elapsed += Duration::from_nanos(16_666_667);
            renderer.apply_input(&input.next_tick().players[0])?;
            renderer.advance_simulation(elapsed)?;
        }
        let feet = Vec3::from_array(renderer.character_snapshot().unwrap().feet);
        let (frame, motion) = renderer.frame_at_current_pose_with_motion(
            project,
            EXTENT,
            elapsed,
            None,
            &mut history,
        )?;
        let lighting = frame.lighting.unwrap();
        let vertices: Vec<_> = lighting
            .vertices
            .iter()
            .filter(|v| v.albedo_metallic[3] == asset.material().metallic)
            .collect();
        assert_eq!(vertices.len(), asset.indices().len());
        assert_eq!(
            motion.unwrap().hdr.unwrap().flat.len(),
            lighting.vertices.len()
        );
        history.commit();
        Ok((
            feet,
            Vec3::from_array(vertices[0].position) - feet,
            Vec3::from_array(vertices[first_limb_corner].position) - feet,
        ))
    };
    let (a, torso_a, limb_a) = sample(225, &mut renderer, &mut input)?;
    let (b, torso_b, limb_b) = sample(20, &mut renderer, &mut input)?;
    assert!((a.z + 2.05).abs() < 0.01 && (b.z - a.z).abs() < 1e-4);
    let rest = Vec3::from_array(
        asset.vertices()[asset.indices()[0] as usize]
            .vertex
            .position,
    );
    assert!((torso_a.x - rest.x).abs() < 1e-4 && (torso_b.z - rest.z).abs() < 1e-4);
    assert!((torso_a.y - torso_b.y).abs() > 0.01);
    assert!((limb_a.z - limb_b.z).abs() > 0.02);
    input.event(key_event(Key::W, false))?;
    input.event(key_event(Key::D, true))?;
    let (c, torso_c, _) = sample(8, &mut renderer, &mut input)?;
    assert!(c.x > b.x + 0.15 && (c.z - b.z).abs() < 1e-4);
    assert!((torso_c.x + rest.z).abs() < 1e-4 && (torso_c.z - rest.x).abs() < 1e-4);
    Ok(())
}

#[test]
fn root_yaw_turns_the_actor_and_skin_once_and_rotates_later_travel() -> Result<()> {
    let mut edit = EditSession::load(&showcase())?;
    edit.execute(EditCommand::SetEntityHdr {
        scene: TURN.into(),
        hdr: Some(Box::new(HdrSettings::default())),
    })?;
    let project = edit.project();
    let index = project.scene_index(Some(TURN))?;
    let asset = project
        .animation_asset(project.scenes[index].root_motion_asset().unwrap())
        .unwrap();
    let mut renderer = SceneRenderer::new(project, index)?;
    let mut input = Router::new(project.input_map())?;
    let mut elapsed = Duration::ZERO;
    let mut sample = |ticks, renderer: &mut SceneRenderer, input: &mut Router| -> Result<_> {
        for _ in 0..ticks {
            elapsed += Duration::from_nanos(16_666_667);
            renderer.apply_input(&input.next_tick().players[0])?;
            renderer.advance_simulation(elapsed)?;
        }
        let report = renderer.character_snapshot().unwrap();
        let feet = Vec3::from_array(report.feet);
        let motion = report.root_motion.unwrap();
        let frame = renderer.frame_at_current_pose(project, EXTENT, elapsed)?;
        let vertex = frame
            .lighting
            .unwrap()
            .vertices
            .iter()
            .find(|v| v.albedo_metallic[3] == asset.material().metallic)
            .unwrap();
        let skin = Vec3::from_array(vertex.position) - feet;
        let actor = renderer
            .authored_geometry
            .as_ref()
            .unwrap()
            .entities()
            .find(|(_, id)| *id == "actor")
            .unwrap()
            .0;
        let rotation = renderer
            .runtime
            .as_ref()
            .unwrap()
            .extracted_transform(actor)
            .unwrap();
        let face = rotation.transform_vector3(Vec3::NEG_Z);
        Ok((feet, motion, skin, face))
    };
    let (start, initial, _, _) = sample(0, &mut renderer, &mut input)?;
    assert!((initial.heading_degrees.unwrap() - 15.0).abs() < 1e-4);
    input.event(key_event(Key::W, true))?;
    let (turned, phase, skin, face) = sample(30, &mut renderer, &mut input)?;
    assert!((turned - start).with_y(0.0).length() < 0.003);
    assert!((phase.heading_degrees.unwrap() - 105.0).abs() < 1e-4);
    assert!((phase.requested_yaw_degrees.unwrap() - 3.0).abs() < 1e-4);
    let rest = Vec3::from_array(
        asset.vertices()[asset.indices()[0] as usize]
            .vertex
            .position,
    );
    let yaw = Quat::from_rotation_y(105.0_f32.to_radians());
    assert!(face.abs_diff_eq(yaw * Vec3::NEG_Z, 1e-5));
    assert!(skin.abs_diff_eq(yaw * rest, 1e-5));
    input.event(key_event(Key::W, false))?;
    let (_, paused, _, _) = sample(8, &mut renderer, &mut input)?;
    assert_eq!(paused.phase_seconds, 0.5);
    assert_eq!(paused.heading_degrees, phase.heading_degrees);
    assert_eq!(paused.requested_yaw_degrees, Some(0.0));
    input.event(key_event(Key::W, true))?;
    let (end, stopped, _, _) = sample(30, &mut renderer, &mut input)?;
    assert!(
        (end - start)
            .with_y(0.0)
            .abs_diff_eq((yaw * Vec3::NEG_Z) * 1.32, 0.004)
    );
    assert_eq!(stopped.phase_seconds, 1.0);
    input.event(key_event(Key::R, true))?;
    let (reset, motion, _, _) = sample(1, &mut renderer, &mut input)?;
    assert_eq!(reset, start);
    assert_eq!(motion.phase_seconds, 0.0);
    assert_eq!(motion.heading_degrees, initial.heading_degrees);
    Ok(())
}
