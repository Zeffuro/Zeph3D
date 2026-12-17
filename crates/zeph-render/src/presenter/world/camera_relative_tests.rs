use glam::Vec3;
use serde_json::{Value, json};
use zeph_input::{Key, Router};
use zeph_rhi::Extent;

use super::*;
use crate::action_replay::advance_replay_tick;

const SIZE: Extent = Extent {
    width: 640,
    height: 360,
};

fn source() -> Value {
    json!({
        "version":1,"title":"Character camera heading","default_scene":"yard",
        "scenes":[{
            "id":"yard","title":"Yard","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"actor","name":"Actor","transform":{"translation":[0,1.0,0]}},
                {"id":"floor","name":"Floor","visual":{"type":"cube"},
                 "transform":{"translation":[0,-0.2,0],"scale":[20,0.2,20]}},
                {"id":"rig","name":"Rig","transform":{"rotation_degrees":[0,90,0]}},
                {"id":"camera","name":"Mount","parent":"rig","transform":{"translation":[0,2,5]}},
                {"id":"aim","name":"Aim","transform":{"translation":[0,1,-1]}}
            ],"character":{"actor":"actor","movement_basis":"camera_yaw","colliders":[{"entity":"floor"}]}},
            "cameras":{"play":"play","views":[
                {"id":"play","name":"Play","attached_to":"camera","pose":{
                    "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,
                    "projection":"perspective","orthographic_depth":0,"fov_y_degrees":60
                }},
                {"id":"preview","name":"Preview","pose":{
                    "target":[0,0,0],"yaw":3.0,"pitch":0,"distance":5,
                    "projection":"perspective","orthographic_depth":0,"fov_y_degrees":60
                }}
            ]}
        }]
    })
}

fn load(value: &Value) -> Result<Project> {
    Project::read_manifest(serde_json::to_vec(value)?.as_slice())
}

fn feet(scene: &SceneRenderer) -> Vec3 {
    Vec3::from_array(scene.character_snapshot().unwrap().feet)
}

#[test]
fn mapped_stick_looks_right_and_up_in_both_perspectives() -> Result<()> {
    use zeph_input::{Control, Device, DeviceKind, Event, GamepadControl};
    for perspective in ["third_person", "first_person"] {
        let mut value = source();
        let scene = &mut value["scenes"][0];
        scene.as_object_mut().unwrap().remove("cameras");
        scene["geometry"]["character"]["camera"] = json!({
            "pitch":0,"yaw":0,"look":{"perspective":perspective}
        });
        let project = load(&value)?;
        for (x, y, sign) in [
            (GamepadControl::LookRight, GamepadControl::LookUp, 1.0),
            (GamepadControl::LookLeft, GamepadControl::LookDown, -1.0),
        ] {
            let mut game = SceneRenderer::new(&project, 0)?;
            let mut router = Router::new(project.input_map())?;
            for control in [x, y] {
                router.event(Event::Button {
                    device: Device {
                        kind: DeviceKind::Gamepad,
                        id: 0,
                    },
                    control: Control::Gamepad(control),
                    pressed: true,
                    modifiers: Default::default(),
                })?;
            }
            game.apply_action_input(&router.next_tick())?;
            advance_replay_tick(&mut game, 0)?;
            let forward = -game.character.as_ref().unwrap().camera().direction();
            assert!(
                forward.x * sign > 0.0 && forward.y * sign > 0.0,
                "{perspective} {forward:?}"
            );
        }
    }
    Ok(())
}

fn travel(project: &Project, key: Key) -> Result<Vec3> {
    let mut scene = SceneRenderer::new(project, 0)?;
    let mut router = Router::new(project.input_map())?;
    router.keyboard_button(key, true, Default::default())?;
    let origin = feet(&scene);
    for tick in 0..12 {
        scene.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut scene, tick)?;
    }
    Ok((feet(&scene) - origin).with_y(0.0))
}

#[test]
fn strafing_rejects_a_play_mount_inheriting_the_actor_rotation_in_either_edit_order() -> Result<()>
{
    use crate::{
        CharacterFacing,
        editing::{EditCommand, EditSession, ReparentMode},
    };
    let mut invalid = source();
    invalid["scenes"][0]["geometry"]["entities"][2]["parent"] = json!("actor");
    invalid["scenes"][0]["geometry"]["character"]["facing"] = json!("camera_yaw");
    assert!(load(&invalid).is_err());
    for mount_first in [true, false] {
        let mut session = EditSession::read_manifest(serde_json::to_vec(&source())?.as_slice())?;
        let mut character = session.project().scenes[0].character().unwrap().clone();
        character.facing = Some(CharacterFacing::CameraYaw);
        let mount = EditCommand::ReparentEntity {
            scene: "yard".into(),
            entity: "rig".into(),
            parent: Some("actor".into()),
            mode: ReparentMode::KeepWorld,
        };
        let strafe = EditCommand::SetCharacter {
            scene: "yard".into(),
            character: Some(Box::new(character)),
        };
        let (first, second) = if mount_first {
            (mount, strafe)
        } else {
            (strafe, mount)
        };
        session.execute(first)?;
        let before = session.manifest_json()?;
        assert!(session.execute(second).is_err());
        assert_eq!(session.manifest_json()?, before);
    }
    Ok(())
}

#[test]
fn smooth_facing_edits_round_trip_and_limit_yaw_without_changing_travel() -> Result<()> {
    use crate::{
        CharacterFacing,
        editing::{EditCommand, EditSession},
    };

    let mut session = EditSession::read_manifest(serde_json::to_vec(&source())?.as_slice())?;
    let original = session.manifest_json()?;
    let mut config = session.project().scenes[0].character().unwrap().clone();
    assert!(
        serde_json::to_value(&config)?
            .get("turn_speed_degrees_per_second")
            .is_none()
    );
    let mut legacy = SceneRenderer::new(session.project(), 0)?;
    assert!(
        legacy
            .character_snapshot()
            .unwrap()
            .heading_degrees
            .is_none()
    );
    config.facing = Some(CharacterFacing::SmoothMovement);
    let edit = |character| EditCommand::SetCharacter {
        scene: "yard".into(),
        character: Some(Box::new(character)),
    };
    for speed in [0.0, -1.0, 3601.0, f32::NAN] {
        config.turn_speed_degrees_per_second = speed;
        assert!(session.execute(edit(config.clone())).is_err());
        assert_eq!(session.manifest_json()?, original);
    }
    config.turn_speed_degrees_per_second = 420.0;
    session.execute(edit(config.clone()))?;
    let saved = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    let project = Project::read_manifest(saved.as_slice())?;
    assert_eq!(project.scenes[0].character().unwrap(), &config);
    let mut play = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    router.keyboard_button(Key::W, true, Default::default())?;
    for tick in 0..15 {
        let input = router.next_tick();
        for scene in [&mut play, &mut legacy] {
            scene.apply_action_input(&input)?;
            advance_replay_tick(scene, tick)?;
        }
        assert_eq!(feet(&play), feet(&legacy));
        let angle = play.character_snapshot().unwrap().heading_degrees.unwrap();
        assert!(
            (angle - (7.0 * (tick + 1) as f32).min(90.0)).abs() < 1e-4,
            "{tick}: {angle}"
        );
    }
    Ok(())
}

#[test]
fn camera_facing_strafes_on_a_mounted_camera_and_follows_idle_orbit() -> Result<()> {
    let mut manifest = source();
    manifest["scenes"][0]["geometry"]["character"]["facing"] = json!("camera_yaw");
    for (basis, expected) in [("world", Vec3::X), ("camera_yaw", Vec3::NEG_Z)] {
        manifest["scenes"][0]["geometry"]["character"]["movement_basis"] = json!(basis);
        let project = load(&manifest)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        let mut router = Router::new(project.input_map())?;
        router.keyboard_button(Key::D, true, Default::default())?;
        let origin = feet(&play);
        for tick in 0..12 {
            play.apply_action_input(&router.next_tick())?;
            advance_replay_tick(&mut play, tick)?;
        }
        assert!(
            (feet(&play) - origin)
                .with_y(0.0)
                .normalize()
                .abs_diff_eq(expected, 1e-5)
        );
        let angle = play.character_snapshot().unwrap().heading_degrees.unwrap();
        assert!((angle - 90.0).abs() < 1e-4, "{angle}");
    }

    manifest["scenes"][0]
        .as_object_mut()
        .unwrap()
        .remove("cameras");
    let project = load(&manifest)?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    router.keyboard_button(Key::L, true, Default::default())?;
    for tick in 0..12 {
        play.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut play, tick)?;
        let snapshot = play.character_snapshot().unwrap();
        let heading = glam::Quat::from_rotation_y(snapshot.heading_degrees.unwrap().to_radians())
            * Vec3::NEG_Z;
        let camera =
            Vec3::from_array(snapshot.camera_target) - Vec3::from_array(snapshot.camera_eye);
        assert!(heading.abs_diff_eq(camera.with_y(0.0).normalize(), 1e-5));
    }
    assert!(
        play.character_snapshot()
            .unwrap()
            .heading_degrees
            .unwrap()
            .abs()
            > 20.0
    );
    Ok(())
}

fn goal_direction(project: &Project) -> Result<Vec3> {
    let scene = &project.scenes[0];
    let (position, yaw) = scene.character_goal_pose(project.collision_layers())?;
    let origin = feet(&SceneRenderer::new(project, 0)?);
    let delta = (Vec3::from_array(position) - origin).with_y(0.0);
    assert!((delta.length() - 3.0).abs() < 1e-5);
    let forward = delta.normalize();
    assert!(forward.dot(glam::Quat::from_rotation_y(yaw.to_radians()) * Vec3::NEG_Z) > 0.99999);
    Ok(forward)
}

#[test]
fn placed_camera_yaw_uses_fixed_mount_and_keeps_other_bases() -> Result<()> {
    let mut manifest = source();
    let mut active = load(&manifest)?;
    assert!(SceneRenderer::new(&active, 0)?.requires_input_tick_simulation());
    let movement = travel(&active, Key::W)?;
    assert!(movement.x < -0.4 && movement.z.abs() < 1e-5, "{movement}");
    assert!(goal_direction(&active)?.dot(movement.normalize()) > 0.99999);
    let strafe = travel(&active, Key::D)?;
    assert!(strafe.z < -0.4 && strafe.x.abs() < 1e-5, "{strafe}");

    // At a vertical view the mount's right axis still defines the floor heading.
    manifest["scenes"][0]["geometry"]["entities"][3]["transform"]["rotation_degrees"] =
        json!([-90, 0, 0]);
    active = load(&manifest)?;
    let vertical = travel(&active, Key::W)?;
    assert!((vertical - movement).length() < 1e-5, "{vertical}");
    assert!(goal_direction(&active)?.dot(vertical.normalize()) > 0.99999);

    let mut unmounted = source();
    unmounted["scenes"][0]["cameras"]["views"][0]
        .as_object_mut()
        .unwrap()
        .remove("attached_to");
    unmounted["scenes"][0]["cameras"]["views"][0]["pose"]["yaw"] =
        json!(std::f32::consts::FRAC_PI_2);
    let fixed = load(&unmounted)?;
    let static_pose = travel(&fixed, Key::W)?;
    assert!((static_pose - movement).length() < 1e-5, "{static_pose}");
    assert!(goal_direction(&fixed)?.dot(static_pose.normalize()) > 0.99999);

    for basis in ["world", "actor_heading"] {
        manifest["scenes"][0]["geometry"]["character"]["movement_basis"] = json!(basis);
        active = load(&manifest)?;
        assert!(!SceneRenderer::new(&active, 0)?.requires_input_tick_simulation());
        let legacy = travel(&active, Key::W)?;
        assert!(legacy.z < -0.4 && legacy.x.abs() < 1e-5, "{legacy}");
        assert_eq!(goal_direction(&active)?, Vec3::NEG_Z);
    }
    Ok(())
}

#[test]
fn goal_uses_the_movement_basis_when_camera_and_actor_disagree() -> Result<()> {
    let mut manifest = source();
    manifest["scenes"][0]["geometry"]["entities"][0]["transform"] =
        json!({"translation":[2,1,-1],"rotation_degrees":[0,-90,0]});
    for (basis, expected) in [
        ("actor_heading", Vec3::X),
        ("camera_yaw", Vec3::NEG_X),
        ("world", Vec3::NEG_Z),
    ] {
        manifest["scenes"][0]["geometry"]["character"]["movement_basis"] = json!(basis);
        let project = load(&manifest)?;
        let forward = goal_direction(&project)?;
        assert!(forward.dot(expected) > 0.99999, "{basis}: {forward}");
        assert!(forward.dot(travel(&project, Key::W)?.normalize()) > 0.99999);
    }
    Ok(())
}

#[test]
fn player_state_3d_hands_held_input_back_to_the_camera_relative_controller() -> Result<()> {
    let mut manifest = source();
    manifest["input_bindings"]["named_actions"] = json!(["lock"]);
    manifest["input_bindings"]["bindings"] = json!([
        {"action":{"named":"lock"},"context":"gameplay","control":{"keyboard":"t"}},
        {"action":"move_forward","context":"gameplay","control":{"keyboard":"w"}},
        {"action":"jump","context":"gameplay","control":{"keyboard":"space"}}
    ]);
    let geometry = &mut manifest["scenes"][0]["geometry"];
    geometry["character"]["motor"] = json!({"jump_enabled":false});
    geometry["entities"][0]["components"] = json!([
        {"type":"zeph/behavior-state-machine","version":1,"fields":{
            "initial":"Free move",
            "states":[{"name":"Free move","motion":{"type":"player_input"}},
                      {"name":"Locked"},
                      {"name":"Redirect","motion":{"type":"motor3d","direction":[0,1]}}],
            "transitions":[
                {"from":"Free move","to":"Locked","when":{"type":"pressed","action":{"named":"lock"}}},
                {"from":"Locked","to":"Redirect","when":{"type":"after_ticks","ticks":10}},
                {"from":"Redirect","to":"Free move","when":{"type":"after_ticks","ticks":6}}
            ]
        }}
    ]);
    geometry["entities"].as_array_mut().unwrap().push(json!({
        "id":"wall","name":"Wall","transform":{"translation":[-2.5,0.5,0],"scale":[0.1,1,3]},
        "components":[{"type":"zeph/box-collider-3d","version":1}]
    }));
    let project = load(&manifest)?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    let advance = |play: &mut SceneRenderer,
                   router: &mut Router,
                   ticks: std::ops::Range<u32>|
     -> Result<()> {
        for tick in ticks {
            play.apply_action_input(&router.next_tick())?;
            advance_replay_tick(play, tick)?;
        }
        Ok(())
    };
    advance(&mut play, &mut router, 0..45)?;
    assert!(play.character_snapshot().unwrap().grounded);
    router.keyboard_button(Key::W, true, Default::default())?;
    advance(&mut play, &mut router, 45..51)?;
    assert!(feet(&play).x < -0.45 && feet(&play).z.abs() < 0.001);
    router.keyboard_button(Key::T, true, Default::default())?;
    advance(&mut play, &mut router, 51..52)?;
    let locked = feet(&play);
    assert_eq!(
        play.behavior_machine_status("actor"),
        Some(("Locked".into(), 0))
    );
    router.keyboard_button(Key::Space, true, Default::default())?;
    advance(&mut play, &mut router, 52..62)?;
    assert!(feet(&play).abs_diff_eq(locked, 0.001));
    assert!(play.character_snapshot().unwrap().grounded);
    advance(&mut play, &mut router, 62..68)?;
    let redirected = feet(&play);
    assert!((redirected.x - locked.x).abs() < 0.001 && redirected.z > locked.z + 0.45);
    assert_eq!(
        play.behavior_machine_status("actor"),
        Some(("Free move".into(), 0))
    );
    advance(&mut play, &mut router, 68..122)?;
    let blocked = feet(&play);
    assert!((-2.08..-1.98).contains(&blocked.x), "{blocked}");
    assert!((blocked.z - redirected.z).abs() < 0.001);
    let restart = SceneRenderer::new(&project, 0)?;
    assert_eq!(
        restart.behavior_machine_status("actor"),
        Some(("Free move".into(), 0))
    );
    assert!(feet(&restart).x.abs() < 0.001);
    Ok(())
}

#[test]
fn placed_camera_yaw_reads_last_fixed_follow_pose_even_after_other_views_draw() -> Result<()> {
    let mut manifest = source();
    manifest["scenes"][0]["geometry"]["character"]["motor"]["gravity"] = json!(0);
    manifest["scenes"][0]["cameras"]["motion"] = json!({
        "play":{"type":"follow","follow":"actor","look_at":"aim","offset":[5,2,1],
            "position_damping":0.1,"aim_damping":0.03}
    });
    let project = load(&manifest)?;
    let scene = &project.scenes[0];
    let play_camera = scene.play_camera_view().unwrap();
    let preview_camera = scene
        .cameras
        .find("preview")
        .unwrap()
        .authored_camera(scene)?;
    let mut plain = SceneRenderer::new(&project, 0)?;
    let mut rendered = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    router.keyboard_button(Key::D, true, Default::default())?;
    let mut first_heading = None;
    for tick in 0..48 {
        let now = plain.simulation_elapsed();
        let heading = (plain.sampled_camera(scene, play_camera)?.rotation() * Vec3::NEG_Z)
            .with_y(0.0)
            .normalize();
        first_heading.get_or_insert(heading);
        let before = feet(&plain);
        let input = router.next_tick();
        rendered.frame_at_current_pose_with_camera(&project, SIZE, now, &preview_camera)?;
        for renderer in [&mut plain, &mut rendered] {
            renderer.apply_action_input(&input)?;
            advance_replay_tick(renderer, tick)?;
        }
        let traveled = (feet(&plain) - before).with_y(0.0).normalize();
        assert!(
            traveled.dot(heading.cross(Vec3::Y)) > 0.99999,
            "{tick}: {traveled} / {heading}"
        );
        assert_eq!(feet(&plain), feet(&rendered));
    }
    let final_heading = (plain.sampled_camera(scene, play_camera)?.rotation() * Vec3::NEG_Z)
        .with_y(0.0)
        .normalize();
    let initial = first_heading.unwrap();
    assert!(final_heading.dot(initial) < 0.99);
    assert!(goal_direction(&project)?.dot(initial) > 0.99999);
    Ok(())
}
