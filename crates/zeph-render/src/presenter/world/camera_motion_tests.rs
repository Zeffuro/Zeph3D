use glam::{Quat, Vec3};
use serde_json::{Value, json};
use zeph_asset::AssetId;
use zeph_rhi::Extent;

use super::*;
use crate::{
    CameraCollisionSource, MotionHistory,
    editing::{EditCommand, EditSession, ReparentMode},
};

mod terrain;

const SIZE: Extent = Extent {
    width: 640,
    height: 360,
};
const FOLLOW: &[u8] = br#"{
    "version":1,"title":"Follow","default_scene":"stage",
    "scenes":[{"id":"stage","title":"Stage","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"rig","name":"Rig","transform":{"scale":[2,1,-1]}},
            {"id":"subject","name":"Subject","parent":"rig","visual":{"type":"cube"}},
            {"id":"focus","name":"Focus","transform":{"translation":[0,1,0]}}
        ]},
        "cameras":{"play":"follow","views":[{"id":"follow","name":"Follow",
            "pose":{"target":[0,0,0],"yaw":0,"pitch":0,"distance":4,
                     "projection":"perspective","orthographic_depth":0,"fov_y_degrees":60}
        }],"motion":{"follow":{"type":"follow","follow":"subject","look_at":"focus",
            "offset":[0,1,6],"offset_space":"target","position_damping":0.2,"aim_damping":0.1,
            "teleport_distance":10}}}
    }]
}"#;

fn actor(renderer: &SceneRenderer, name: &str) -> zeph_scene::EntityId {
    renderer
        .authored_geometry
        .as_ref()
        .unwrap()
        .entities()
        .find_map(|(id, entity)| (entity == name).then_some(id))
        .unwrap()
}

fn move_actor(renderer: &mut SceneRenderer, name: &str, position: Vec3) -> Result<()> {
    let id = actor(renderer, name);
    renderer
        .runtime
        .as_mut()
        .unwrap()
        .publish_translation(id, position)
}

#[test]
fn camera_follow_samples_fixed_ticks_and_snaps_to_teleports() -> Result<()> {
    let project = Project::read_manifest(FOLLOW)?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let mut batched = SceneRenderer::new(&project, 0)?;
    let mut split = SceneRenderer::new(&project, 0)?;
    let initial = batched.sampled_camera(scene, view)?;
    assert_eq!(initial.eye(), [0.0, 1.0, 6.0]);
    assert_eq!(initial.rotation(), Quat::IDENTITY);
    for renderer in [&mut batched, &mut split] {
        move_actor(renderer, "subject", Vec3::X)?;
        move_actor(renderer, "focus", Vec3::new(4.0, 1.0, 0.0))?;
    }
    for time in [17, 34, 50, 67, 84, 100] {
        split.advance_simulation(Duration::from_millis(time))?;
    }
    batched.advance_simulation(Duration::from_millis(100))?;
    let damped = batched.sampled_camera(scene, view)?;
    assert_eq!(damped, split.sampled_camera(scene, view)?);
    assert!((0.5..1.0).contains(&damped.eye()[0]), "{damped:?}");
    let heading = damped.rotation() * Vec3::NEG_Z;
    assert!((0.2..0.5).contains(&heading.x), "{heading:?}");

    move_actor(&mut batched, "subject", Vec3::new(20.0, 0.0, 0.0))?;
    batched.frame(&project, SIZE, Duration::from_millis(117))?;
    assert_eq!(batched.sampled_camera(scene, view)?.eye(), [40.0, 1.0, 6.0]);
    assert_eq!(batched.camera_motion_cut(scene), Some((1, 0)));
    assert_eq!(view.authored_camera(scene)?.eye(), initial.eye());
    Ok(())
}

fn collision_manifest() -> Result<serde_json::Value> {
    let mut value: serde_json::Value = serde_json::from_slice(FOLLOW)?;
    let scene = &mut value["scenes"][0];
    scene["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
        .extend([
            serde_json::json!({"id":"wall","name":"Wall",
            "transform":{"translation":[0,1,3],"scale":[1,1,0.15]},
            "components":[{"type":"zeph/camera-obstacle","version":1}]}),
            serde_json::json!({"id":"target-proxy","name":"Target obstacle","parent":"subject",
            "components":[{"type":"zeph/camera-obstacle","version":1}]}),
        ]);
    scene["cameras"]["motion"]["follow"]["collision"] = serde_json::json!({
        "pivot_height":1.0,"radius":0.3,"recovery_damping":0.25
    });
    Ok(value)
}

fn solid_collision_manifest() -> Result<Value> {
    let mut value = collision_manifest()?;
    value["collision_layers"] = json!([
        {"id":"world/other","name":"Other"},
        {"id":"world/wall","name":"Wall"}
    ]);
    let scene = &mut value["scenes"][0];
    let entities = scene["geometry"]["entities"].as_array_mut().unwrap();
    entities[1].as_object_mut().unwrap().remove("parent");
    entities[3].as_object_mut().unwrap().remove("components");
    entities[3]["transform"]["rotation_degrees"] = json!([0, 90, 0]);
    entities[3]["transform"]["scale"] = json!([-0.15, 1, 1]);
    entities.extend([
        json!({"id":"actor","name":"Actor","transform":{"translation":[8,0.02,0]}}),
        json!({"id":"floor","name":"Floor",
            "transform":{"translation":[8,-0.2,0],"scale":[2,0.2,2]}}),
        json!({"id":"mount","name":"Mount","transform":{"translation":[0,1,1.2]}}),
        json!({"id":"decor","name":"Decor",
            "transform":{"translation":[0,1,1.6],"scale":[1,1,0.15]},
            "components":[{"type":"zeph/camera-obstacle","version":1}]}),
    ]);
    scene["geometry"]["character"] = json!({
        "actor":"actor","colliders":[
            {"entity":"floor"},
            {"entity":"wall","membership":["world/wall"]},
            {"entity":"subject"},
            {"entity":"mount"}
        ]
    });
    scene["cameras"]["views"][0]["attached_to"] = json!("mount");
    scene["cameras"]["motion"]["follow"]["collision"]["source"] = json!("solid_colliders");
    scene["cameras"]["motion"]["follow"]["obstruction_mask"] = json!(["world/wall"]);
    Ok(value)
}

fn solid_sample(project: &Project) -> Result<EditorCamera> {
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let edit = view.authored_camera_with_layers(scene, project.collision_layers())?;
    assert_eq!(
        edit,
        EditorCamera::for_scene_with_layers(scene, project.collision_layers())
    );
    assert_eq!(
        edit,
        SceneRenderer::authored(project, 0)?.sampled_camera(scene, view)?
    );
    let mut play = SceneRenderer::new(project, 0)?;
    assert_eq!(edit, play.sampled_camera(scene, view)?);
    play.capture_viewport_projection(true);
    play.frame_at_current_pose(project, SIZE, Duration::ZERO)?;
    assert_eq!(
        play.captured_viewport_projection()
            .unwrap()
            .clip_from_world(),
        edit.view(SIZE, scene.style).clip.to_cols_array_2d()
    );
    Ok(edit)
}

#[test]
fn camera_follow_solid_boxes_match_edit_play_and_ignore_legacy_proxies() -> Result<()> {
    let value = solid_collision_manifest()?;
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let view = project.scenes[0].cameras.find("follow").unwrap();
    assert!(view.authored_camera(&project.scenes[0]).is_err());
    let solid = solid_sample(&project)?;
    assert!((solid.eye()[2] - 2.53).abs() < 0.002, "{solid:?}");

    let mut legacy = value;
    let follow = &mut legacy["scenes"][0]["cameras"]["motion"]["follow"];
    follow["collision"]
        .as_object_mut()
        .unwrap()
        .remove("source");
    follow.as_object_mut().unwrap().remove("obstruction_mask");
    let legacy = EditSession::read_manifest(serde_json::to_vec(&legacy)?.as_slice())?;
    let cameras = &legacy.project().scenes[0].cameras;
    let Some(CameraMotion::Follow(follow)) = cameras.motion("follow") else {
        anyhow::bail!("missing Follow settings");
    };
    assert_eq!(
        follow.collision.unwrap().source,
        CameraCollisionSource::CameraObstacles
    );
    let serialized = serde_json::to_value(cameras)?;
    assert!(
        serialized["motion"]["follow"]["collision"]
            .get("source")
            .is_none()
    );
    assert!(
        serialized["motion"]["follow"]
            .get("obstruction_mask")
            .is_none()
    );
    let legacy = solid_sample(legacy.project())?;
    assert!((legacy.eye()[2] - 1.13).abs() < 0.002, "{legacy:?}");
    Ok(())
}

#[test]
fn camera_follow_solid_boxes_work_without_a_scene_character() -> Result<()> {
    let mut value = solid_collision_manifest()?;
    let scene = &mut value["scenes"][0];
    scene["geometry"]
        .as_object_mut()
        .unwrap()
        .remove("character");
    scene["geometry"]["entities"][3]["components"] =
        json!([{"type":"zeph/box-collider-3d","version":1}]);
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let camera = solid_sample(&project)?;
    assert!((camera.eye()[2] - 2.53).abs() < 0.002, "{camera:?}");
    Ok(())
}

#[test]
fn camera_follow_and_physics_preserve_box_after_reflected_keep_world_reparent() -> Result<()> {
    let mut value = solid_collision_manifest()?;
    let geometry = &mut value["scenes"][0]["geometry"];
    geometry.as_object_mut().unwrap().remove("character");
    let entities = geometry["entities"].as_array_mut().unwrap();
    entities[3]["transform"]["rotation_degrees"] = json!([0, 0, 0]);
    entities[3]["transform"]["scale"] = json!([3, 1, 0.15]);
    entities[3]["components"] = json!([{"type":"zeph/box-collider-3d","version":1}]);
    entities.push(json!({"id":"group","name":"Reflected Group","transform": {
        "rotation_degrees":[0,22.5,0], "scale":[-1,1,1]
    }}));

    let mut edit = EditSession::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let check = |project: &Project| -> Result<()> {
        let camera = solid_sample(project)?;
        assert!((camera.eye()[2] - 2.53).abs() < 0.002, "{camera:?}");
        let mut world = zeph_physics::PhysicsWorld3d::new(Vec3::ZERO, 1.0 / 60.0)?;
        crate::spatial_motors::insert_hierarchy_fixed_boxes(
            &mut world,
            project.scenes[0].entities().unwrap(),
            project.collision_layers(),
        )?;
        world.step();
        let hit = world.raycast_solids(Vec3::Y, Vec3::Z, 6.0, 2)?.unwrap();
        assert!((hit.distance - 2.85).abs() < 0.002, "{hit:?}");
        Ok(())
    };
    check(edit.project())?;
    edit.execute(EditCommand::ReparentEntity {
        scene: "stage".into(),
        entity: "wall".into(),
        parent: Some("group".into()),
        mode: ReparentMode::KeepWorld,
    })?;
    check(edit.project())?;
    Ok(())
}

#[test]
fn camera_follow_solid_mask_respects_layers_triggers_and_disabled_collision() -> Result<()> {
    let source = solid_collision_manifest()?;
    let sample = |value: &Value| {
        let project = Project::read_manifest(serde_json::to_vec(value)?.as_slice())?;
        solid_sample(&project)
    };
    for mask in [json!([]), json!(["world/other"])] {
        let mut value = source.clone();
        value["scenes"][0]["cameras"]["motion"]["follow"]["obstruction_mask"] = mask;
        assert_eq!(sample(&value)?.eye(), [0.0, 1.0, 6.0]);
    }

    let mut value = source.clone();
    value["scenes"][0]["cameras"]["motion"]["follow"]["obstruction_mask"] = Value::Null;
    let all = sample(&value)?;
    assert!((all.eye()[2] - 2.53).abs() < 0.002, "{all:?}");
    value["scenes"][0]["geometry"]["character"]["colliders"][1]["trigger"] = json!(true);
    assert_eq!(sample(&value)?.eye(), [0.0, 1.0, 6.0]);
    value["scenes"][0]["geometry"]["character"]["colliders"][1]["trigger"] = json!(false);
    value["scenes"][0]["geometry"]["character"]["colliders"][1]["membership"] = json!([]);
    assert_eq!(sample(&value)?.eye(), [0.0, 1.0, 6.0]);

    let mut value = source;
    value["scenes"][0]["cameras"]["motion"]["follow"]["collision"] = Value::Null;
    assert_eq!(sample(&value)?.eye(), [0.0, 1.0, 6.0]);
    Ok(())
}

#[test]
fn camera_follow_solid_boxes_preserve_legacy_character_layer_membership() -> Result<()> {
    let mut value = solid_collision_manifest()?;
    let character = &mut value["scenes"][0]["geometry"]["character"];
    character["motor"] = json!({"collision_mask":1});
    character["colliders"][1]
        .as_object_mut()
        .unwrap()
        .remove("membership");
    let mut session = EditSession::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    assert_eq!(solid_sample(session.project())?.eye(), [0.0, 1.0, 6.0]);
    let mut layers = session.project().collision_layers().to_vec();
    layers.reverse();
    session.execute(EditCommand::SetCollisionLayers { layers })?;
    let solid = solid_sample(session.project())?;
    assert!((solid.eye()[2] - 2.53).abs() < 0.002, "{solid:?}");
    session.execute(EditCommand::Undo {})?;
    assert_eq!(solid_sample(session.project())?.eye(), [0.0, 1.0, 6.0]);
    Ok(())
}

#[test]
fn camera_follow_obstruction_mask_rejects_bad_project_data_and_edits() -> Result<()> {
    let mut source = solid_collision_manifest()?;
    for (mask, message) in [
        (
            json!(["world/missing"]),
            "unknown collision layer world/missing",
        ),
        (
            json!(["world/wall", "world/wall"]),
            "duplicate collision layer world/wall",
        ),
    ] {
        source["scenes"][0]["cameras"]["motion"]["follow"]["obstruction_mask"] = mask;
        let error = Project::read_manifest(serde_json::to_vec(&source)?.as_slice()).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }

    source["scenes"][0]["cameras"]["motion"]["follow"]["obstruction_mask"] = json!(["world/other"]);
    let mut session = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    let before = session.manifest_json()?;
    let revision = session.revision();
    let mut cameras = session.project().scenes[0].cameras.clone();
    let Some(CameraMotion::Follow(mut follow)) = cameras.motion("follow").cloned() else {
        anyhow::bail!("missing Follow settings");
    };
    follow.obstruction_mask = Some(vec![AssetId::parse("world/missing")?]);
    cameras.set_motion("follow".into(), Some(CameraMotion::Follow(follow)));
    let error = session
        .execute(EditCommand::SetSceneCameras {
            scene: "stage".into(),
            cameras,
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("unknown collision layer world/missing"));
    let layers = session.project().collision_layers()[1..].to_vec();
    let error = session
        .execute(EditCommand::SetCollisionLayers { layers })
        .unwrap_err();
    assert!(format!("{error:#}").contains("unknown collision layer world/other"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}

#[test]
fn camera_follow_tracks_solids_on_authored_moving_platforms() -> Result<()> {
    let mut value = solid_collision_manifest()?;
    let scene = &mut value["scenes"][0];
    scene["geometry"]["character"]["colliders"][1]["motion"] =
        json!({"axis":[1,0,0],"amplitude":20,"period_seconds":0.5});
    scene["cameras"]["motion"]["follow"]["collision"]["recovery_damping"] = json!(0);
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let initial = renderer.sampled_camera(scene, view)?;
    assert!((initial.eye()[2] - 2.53).abs() < 0.002, "{initial:?}");
    renderer.apply_input(&PlayerActions::default())?;
    renderer.advance_simulation(Duration::from_millis(17))?;
    assert_eq!(renderer.sampled_camera(scene, view)?.eye(), [0.0, 1.0, 6.0]);
    Ok(())
}

#[test]
fn camera_follow_collision_retracts_in_edit_and_at_fixed_ticks() -> Result<()> {
    let project = Project::read_manifest(serde_json::to_vec(&collision_manifest()?)?.as_slice())?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let initial = renderer.sampled_camera(scene, view)?;
    assert_eq!(view.authored_camera(scene)?, initial);
    assert!((initial.eye()[2] - 2.53).abs() < 0.002, "{initial:?}");

    move_actor(&mut renderer, "wall", Vec3::new(4.0, 1.0, 3.0))?;
    renderer.advance_simulation(Duration::from_millis(17))?;
    let recovering = renderer.sampled_camera(scene, view)?;
    assert!((2.7..3.0).contains(&recovering.eye()[2]), "{recovering:?}");
    renderer.advance_simulation(Duration::from_millis(250))?;
    let recovering_later = renderer.sampled_camera(scene, view)?;
    assert!(
        (4.0..6.0).contains(&recovering_later.eye()[2]),
        "{recovering_later:?}"
    );

    move_actor(&mut renderer, "wall", Vec3::new(0.0, 1.0, 3.0))?;
    renderer.frame(&project, SIZE, Duration::from_millis(267))?;
    let retracted = renderer.sampled_camera(scene, view)?;
    assert!((retracted.eye()[2] - 2.53).abs() < 0.002, "{retracted:?}");
    assert_eq!(view.authored_camera(scene)?, initial);
    Ok(())
}

#[test]
fn camera_follow_collision_requires_a_valid_follow_target_and_probe() -> Result<()> {
    let mut value = collision_manifest()?;
    let motion = &mut value["scenes"][0]["cameras"]["motion"]["follow"];
    motion.as_object_mut().unwrap().remove("follow");
    let error = Project::read_manifest(serde_json::to_vec(&value)?.as_slice()).unwrap_err();
    assert!(format!("{error:#}").contains("requires a Follow target"));

    let mut value = collision_manifest()?;
    value["scenes"][0]["cameras"]["motion"]["follow"]["collision"]["radius"] =
        serde_json::json!(0.0);
    let error = Project::read_manifest(serde_json::to_vec(&value)?.as_slice()).unwrap_err();
    assert!(format!("{error:#}").contains("outside its supported range"));
    Ok(())
}

#[test]
fn camera_follow_collision_resamples_a_box_crossing_between_ticks() -> Result<()> {
    check_interpolated_crossing(collision_manifest()?)
}

#[test]
fn camera_follow_solid_collision_resamples_a_box_crossing_between_ticks() -> Result<()> {
    check_interpolated_crossing(solid_collision_manifest()?)
}

fn check_interpolated_crossing(mut value: Value) -> Result<()> {
    use zeph_physics::{BodyDesc3d, BodyKind, PhysicsWorld3d};

    let wall = &mut value["scenes"][0]["geometry"]["entities"][3];
    wall["transform"]["translation"] = serde_json::json!([-2.0, 1.0, 3.0]);
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let mut parts = super::build(scene, &project, None, Some(&mut Default::default()))?;
    let runtime = parts.runtime.as_mut().unwrap();
    let authored = parts.authored.as_ref().unwrap();
    let wall = authored
        .entities()
        .find(|&(_, name)| name == "wall")
        .unwrap()
        .0;
    let mut world = PhysicsWorld3d::new(Vec3::ZERO, zeph_scene::physics::STEP_SECONDS)?;
    let body = world.insert_body(BodyDesc3d {
        kind: BodyKind::Kinematic,
        position: Vec3::new(-2.0, 1.0, 3.0),
        rotation: runtime.fixed_rigid_transform(wall).unwrap().1,
        linear_velocity: Vec3::X * 240.0,
    })?;
    runtime.bind_physics_3d(world, vec![(wall, body)])?;
    let layers = project.collision_layers();
    attach_camera_tracking(scene, runtime, authored, None, layers)?;

    assert_eq!(
        super::camera_tracking::sample(Some(runtime), scene, view, layers)?.eye()[2],
        6.0
    );
    runtime.advance(Duration::from_millis(25))?;
    let sampled_wall = runtime.extracted_rigid_transform(wall).unwrap().0;
    assert!(sampled_wall.x.abs() < 0.001, "{sampled_wall:?}");
    let blocked = super::camera_tracking::sample(Some(runtime), scene, view, layers)?;
    assert!((blocked.eye()[2] - 2.53).abs() < 0.002, "{blocked:?}");
    runtime.advance_current_pose(Duration::ZERO)?;
    let clear = super::camera_tracking::sample(Some(runtime), scene, view, layers)?;
    assert_eq!(clear.eye()[2], 6.0);
    Ok(())
}

#[test]
fn camera_motion_prevents_removing_a_referenced_target() -> Result<()> {
    let mut session = EditSession::read_manifest(FOLLOW)?;
    let error = session
        .execute(EditCommand::DeleteEntity {
            scene: "stage".into(),
            entity: "focus".into(),
        })
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("references a missing target"),
        "{error:#}"
    );
    assert!(!session.is_dirty());
    Ok(())
}

#[test]
fn camera_path_play_cuts_reset_motion_history() -> Result<()> {
    let mut value: serde_json::Value = serde_json::from_slice(FOLLOW)?;
    value["scenes"][0]["cameras"]["motion"]["follow"] = serde_json::json!({
        "type":"path","keys":[
            {"time":0,"interpolation":"hold","pose":{
                "target":[0,0,0],"yaw":0,"pitch":0,"distance":6,
                "projection":"perspective","orthographic_depth":0,"fov_y_degrees":54}},
            {"time":0.125,"interpolation":"smooth","pose":{
                "target":[0,0,0],"yaw":0.5,"pitch":0.1,"distance":6,
                "projection":"perspective","orthographic_depth":0,"fov_y_degrees":56}},
            {"time":0.5,"interpolation":"linear","pose":{
                "target":[0,0,0],"yaw":0.8,"pitch":0.3,"distance":7,
                "projection":"perspective","orthographic_depth":0,"fov_y_degrees":65}}
        ]
    });
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let mut history = MotionHistory::default();
    let mut frame = |renderer: &mut SceneRenderer, millis| -> Result<_> {
        let (_, motion) = renderer.frame_at_current_pose_with_motion(
            &project,
            SIZE,
            Duration::from_millis(millis),
            None,
            &mut history,
        )?;
        let continuous = motion.unwrap().continuous;
        history.commit();
        Ok(continuous)
    };
    assert!(!frame(&mut renderer, 0)?);
    assert!(frame(&mut renderer, 100)?);
    assert_eq!(renderer.sampled_camera(scene, view)?.eye(), [0.0, 0.0, 6.0]);
    assert!(!frame(&mut renderer, 134)?);
    assert_ne!(renderer.sampled_camera(scene, view)?.eye(), [0.0, 0.0, 6.0]);
    assert!(frame(&mut renderer, 167)?);
    Ok(())
}
