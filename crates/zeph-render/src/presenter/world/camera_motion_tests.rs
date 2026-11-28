use glam::{Quat, Vec3};
use zeph_rhi::Extent;

use super::*;
use crate::{
    MotionHistory,
    editing::{EditCommand, EditSession},
};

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
    use zeph_physics::{BodyDesc3d, BodyKind, PhysicsWorld3d};

    let mut value = collision_manifest()?;
    let wall = &mut value["scenes"][0]["geometry"]["entities"][3];
    wall["transform"]["translation"] = serde_json::json!([-2.0, 1.0, 3.0]);
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let mut parts = super::build(scene, &project, None, true)?;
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
        linear_velocity: Vec3::X * 240.0,
        ..Default::default()
    })?;
    runtime.bind_physics_3d(world, vec![(wall, body)])?;
    attach_camera_tracking(scene, runtime, authored, None)?;

    assert_eq!(
        super::camera_tracking::sample(Some(runtime), scene, view)?.eye()[2],
        6.0
    );
    runtime.advance(Duration::from_millis(25))?;
    let sampled_wall = runtime.extracted_rigid_transform(wall).unwrap().0;
    assert!(sampled_wall.x.abs() < 0.001, "{sampled_wall:?}");
    let blocked = super::camera_tracking::sample(Some(runtime), scene, view)?;
    assert!((blocked.eye()[2] - 2.53).abs() < 0.002, "{blocked:?}");
    runtime.advance_current_pose(Duration::ZERO)?;
    let clear = super::camera_tracking::sample(Some(runtime), scene, view)?;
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
