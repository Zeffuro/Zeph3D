use glam::Vec3;
use serde_json::{Value, json};
use zeph_input::{Key, Router};
use zeph_rhi::Extent;

use super::*;
use crate::action_replay::advance_replay_tick;

mod jump;
mod trigger;

fn project(entities: Value, input: Value) -> Result<Project> {
    let manifest = json!({
        "version": 1, "title": "3D motor tests", "default_scene": "main",
        "input_bindings": input,
        "scenes": [{
            "id": "main", "title": "Main", "background": [0.02, 0.04, 0.06],
            "geometry": entities,
        }]
    });
    Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
}

fn advance(
    scene: &mut SceneRenderer,
    router: &mut Router,
    ticks: std::ops::Range<u32>,
) -> Result<()> {
    for tick in ticks {
        scene.apply_action_input(&router.next_tick())?;
        advance_replay_tick(scene, tick)?;
    }
    Ok(())
}

#[test]
fn player_state_3d_only_drives_its_motor_while_active() -> Result<()> {
    let project = project(
        json!({"type":"entities","entities":[
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[10,0.2,10]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"player","name":"Player","components":[
                {"type":"zeph/character-motor-3d","version":1,"fields":{"speed":3,"jump_enabled":false}},
                {"type":"zeph/behavior-state-machine","version":1,"fields":{
                    "initial":"Drive",
                    "states":[{"name":"Drive","motion":{"type":"player_input"}},{"name":"Hold"}],
                    "transitions":[{"from":"Drive","to":"Hold","when":{"type":"pressed","action":"interact"}}]
                }}]},
            {"id":"parked","name":"Parked","transform":{"translation":[0,0,-2]},
             "components":[{"type":"zeph/character-motor-3d","version":1}]}
        ]}),
        Value::Null,
    )?;
    assert!(project.scene_uses_action_input(0));
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    router.keyboard_button(Key::D, true, Default::default())?;
    router.keyboard_button(Key::Space, true, Default::default())?;
    advance(&mut scene, &mut router, 0..15)?;
    let moving = scene.spatial_motor_snapshots().unwrap();
    assert_eq!(moving[0].entity, "parked");
    assert_eq!(moving[0].feet[0], 0.0);
    assert_eq!(moving[1].entity, "player");
    assert!(moving[1].feet[0] > 0.65 && moving[1].grounded, "{moving:?}");
    let moving_x = moving[1].feet[0];

    router.keyboard_button(Key::E, true, Default::default())?;
    advance(&mut scene, &mut router, 15..30)?;
    let held = scene.spatial_motor_snapshots().unwrap();
    assert!((held[1].feet[0] - moving_x).abs() <= 0.055, "{held:?}");
    assert_eq!(held[1].horizontal_speed, 0.0);
    Ok(())
}

#[test]
fn state_motor_3d_falls_in_hold_and_moves_in_world_space_under_a_fixed_anchor() -> Result<()> {
    let project = project(
        json!({
            "type": "entities",
            "entities": [
                {"id": "floor", "name": "Floor", "transform": {"translation": [0,-0.2,0], "scale": [20,0.2,20]},
                 "components": [{"type": "zeph/box-collider-3d", "version": 1}]},
                {"id": "anchor", "name": "Anchor", "transform": {
                    "translation": [2,0,1], "rotation_degrees": [0,90,0], "scale": [2,2,2]
                }},
                {"id": "actor", "name": "Actor", "parent": "anchor", "visual": {"type": "cube"},
                 "transform": {"translation": [1,1,0], "scale": [0.2,0.3,0.2]},
                 "components": [
                     {"type": "zeph/character-motor-3d", "version": 1,
                      "fields": {"speed": 2, "feet_offset": -0.3, "face_movement": true}},
                     {"type": "zeph/behavior-state-machine", "version": 1, "fields": {
                         "initial": "Hold",
                         "states": [{"name": "Hold"}, {"name": "Advance", "motion": {"type": "motor3d", "direction": [1,0]}}],
                         "transitions": [{"from": "Hold", "to": "Advance", "when": {"type": "pressed", "action": {"named": "cue"}}}]
                     }}
                 ]}
            ]
        }),
        json!({
            "named_actions": ["cue"],
            "bindings": [{"action": {"named": "cue"}, "context": "gameplay", "control": {"keyboard": "t"}}]
        }),
    )?;
    assert!(project.scene_uses_action_input(0));
    assert_eq!(
        project.authored_batching(0, project.scenes[0].entities().unwrap())?,
        crate::AuthoredBatching::CharacterRigidVisuals
    );
    let mut scene = SceneRenderer::new(&project, 0)?;
    assert!(scene.requires_synchronized_actor_ticks());
    assert!(scene.requires_input_tick_simulation());
    assert!(scene.character_snapshot().is_none());
    let first = scene.spatial_motor_snapshots().unwrap();
    assert!(Vec3::from_array(first[0].feet).abs_diff_eq(Vec3::new(2.0, 1.7, -1.0), 0.001));
    let mut router = Router::new(project.input_map())?;
    advance(&mut scene, &mut router, 0..60)?;
    let held = scene.spatial_motor_snapshots().unwrap();
    assert!(held[0].grounded && held[0].feet[1] < 0.05, "{held:?}");
    assert!(held[0].horizontal_speed < 0.001, "{held:?}");
    router.keyboard_button(Key::T, true, Default::default())?;
    advance(&mut scene, &mut router, 60..91)?;
    let moving = scene.spatial_motor_snapshots().unwrap();
    assert!(
        Vec3::from_array(moving[0].feet).abs_diff_eq(Vec3::new(3.0, 0.02, -1.0), 0.025),
        "{moving:?}"
    );
    assert!(
        (moving[0].horizontal_speed - 2.0).abs() < 0.02,
        "{moving:?}"
    );
    let expected_origin = Vec3::from_array(moving[0].feet) + Vec3::Y * 0.3;
    let time =
        Duration::from_nanos((91_u64 * 1_000_000_000).div_ceil(u64::from(zeph_scene::FIXED_HZ)));
    let frame = scene.frame_at_current_pose(
        &project,
        Extent {
            width: 640,
            height: 360,
        },
        time,
    )?;
    assert!(frame.vertex_count() > 0);
    let model = scene
        .runtime
        .as_ref()
        .unwrap()
        .with_render_world(|world| world.instances()[0].transform);
    assert!(model.w_axis.truncate().abs_diff_eq(expected_origin, 0.001));
    assert!(model.z_axis.truncate().normalize().dot(Vec3::NEG_X) > 0.999);
    Ok(())
}

#[test]
fn hierarchy_box_colliders_support_motors_and_block_the_placed_follow_camera() -> Result<()> {
    let mut manifest = json!({
        "version": 1, "title": "Hierarchy box colliders", "default_scene": "main",
        "collision_layers": [
            {"id": "world/first", "name": "First"},
            {"id": "world/second", "name": "Second"}
        ],
        "scenes": [{
            "id": "main", "title": "Main", "background": [0,0,0],
            "geometry": {"type": "entities", "entities": [
                {"id": "wall", "name": "Wall", "parent": "wall-anchor",
                 "transform": {"translation": [0,0.5,0], "scale": [-3,1,0.15]},
                 "components": [{"type": "zeph/box-collider-3d", "version": 1}]},
                {"id": "floor", "name": "Floor", "parent": "room",
                 "transform": {"translation": [1,-0.7,-2], "scale": [6,0.2,6]},
                 "components": [{"type": "zeph/box-collider-3d", "version": 1}]},
                {"id": "wall-anchor", "name": "Wall Anchor", "parent": "room",
                 "transform": {"rotation_degrees": [0,-45,0]}},
                {"id": "room", "name": "Room", "transform": {
                    "translation": [0,0.5,4], "rotation_degrees": [0,45,0], "scale": [2,1,1]
                }},
                {"id": "observer", "name": "Observer"},
                {"id": "actor", "name": "Actor", "transform": {"translation": [0,0.8,0]},
                 "components": [
                     {"type": "zeph/character-motor-3d", "version": 1, "fields": {"speed": 2}},
                     {"type": "zeph/behavior-state-machine", "version": 1, "fields": {
                         "initial": "Advance", "states": [
                             {"name": "Advance", "motion": {"type": "motor3d", "direction": [0,1]}}
                         ]
                     }}
                 ]},
                {"id": "player", "name": "Player", "transform": {"translation": [1,0.8,0]}}
            ]},
            "cameras": {"play": "follow", "views": [{"id": "follow", "name": "Follow",
                "pose": {"target": [0,0,0], "yaw": 0, "pitch": 0, "distance": 4,
                         "projection": "perspective", "orthographic_depth": 0, "fov_y_degrees": 60}
            }], "motion": {"follow": {"type": "follow", "follow": "observer", "offset": [0,1,6],
                "collision": {"source": "solid_colliders"}, "obstruction_mask": ["world/second"]
            }}}
        }]
    });
    for shared_world in [false, true] {
        if shared_world {
            manifest["scenes"][0]["geometry"]["character"] = json!({
                "actor": "player", "motor": {"speed": 2, "jump_enabled": false, "collision_mask": 2},
                "colliders": []
            });
        }
        let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
        let scene = &project.scenes[0];
        let view = scene.cameras.find("follow").unwrap();
        let edit_camera = view.authored_camera_with_layers(scene, project.collision_layers())?;
        let mut play = SceneRenderer::new(&project, 0)?;
        let camera_eye = Vec3::new(0.0, 1.0, 1.955);
        assert!(Vec3::from_array(edit_camera.eye()).abs_diff_eq(camera_eye, 0.002));
        assert!(
            Vec3::from_array(play.sampled_camera(scene, view)?.eye())
                .abs_diff_eq(camera_eye, 0.002)
        );

        assert!(!play.spatial_motor_snapshots().unwrap()[0].grounded);
        let mut router = Router::new(project.input_map())?;
        router.keyboard_button(Key::S, true, Default::default())?;
        advance(&mut play, &mut router, 0..35)?;
        let walking = &play.spatial_motor_snapshots().unwrap()[0];
        assert!(
            walking.grounded && (0.4..1.7).contains(&walking.feet[2]),
            "{walking:?}"
        );
        advance(&mut play, &mut router, 35..120)?;
        let stopped = &play.spatial_motor_snapshots().unwrap()[0];
        let stop = Vec3::new(0.0, 0.02, 1.905);
        assert!(
            stopped.grounded
                && stopped.horizontal_speed < 0.02
                && Vec3::from_array(stopped.feet).abs_diff_eq(stop, 0.04),
            "{stopped:?}"
        );
        if shared_world {
            let player = play.character_snapshot().unwrap();
            assert_eq!(player.ground, Some("floor"));
            assert!(
                Vec3::from_array(player.feet).abs_diff_eq(stop + Vec3::X, 0.04),
                "{player:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn shared_gameplay_graph_powers_independent_outpost_actors_and_reaches_the_exit() -> Result<()> {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../projects/showcase/sentry-outpost.project.json");
    let project = Project::load_manifest(&manifest)?;
    let authored = project.scenes[0].entities().unwrap();
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    advance(&mut scene, &mut router, 0..100)?;
    let motors = scene.spatial_motor_snapshots().unwrap();
    let west = motors.iter().find(|actor| actor.feet[0] < 0.0).unwrap();
    let east = motors.iter().find(|actor| actor.feet[0] > 0.0).unwrap();
    assert!(authored.prefab_member(west.entity).is_some());
    assert_eq!(east.entity, "east");
    let binding = |id: &str| {
        authored
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .unwrap()
            .components
            .behavior_graph_binding()
            .unwrap()
    };
    assert_eq!(binding(west.entity).graph, binding(east.entity).graph);
    assert_ne!(binding(west.entity).sensors, binding(east.entity).sensors);
    assert!(west.grounded && east.grounded, "{motors:?}");
    assert!(
        west.horizontal_speed < 0.15 && east.horizontal_speed > 0.7,
        "{motors:?}"
    );
    assert!(west.feet[2] - east.feet[2] > 1.0, "{motors:?}");
    let visual = |motor: &str| {
        authored
            .entities
            .iter()
            .find(|entity| {
                entity.parent.as_deref() == Some(motor)
                    && entity.components.has_animation_state_machine()
            })
            .unwrap()
            .id
            .as_str()
    };
    assert_eq!(
        scene
            .animation_machine_state(visual(west.entity))
            .unwrap()
            .0,
        "Idle"
    );
    assert_eq!(
        scene
            .animation_machine_state(visual(east.entity))
            .unwrap()
            .0,
        "Walk"
    );
    let west = west.entity.to_string();
    let east = east.entity.to_string();
    assert_eq!(scene.character_snapshot().unwrap().ground, Some("deck"));

    let mut tick = 100;
    let mut travel = |scene: &mut SceneRenderer, key, duration| -> Result<()> {
        router.keyboard_button(key, true, Default::default())?;
        advance(scene, &mut router, tick..tick + duration)?;
        tick += duration;
        router.keyboard_button(key, false, Default::default())?;
        Ok(())
    };
    let value =
        |scene: &SceneRenderer, name: &str| scene.gameplay_values().unwrap().get(name).cloned();
    travel(&mut scene, Key::W, 100)?;
    assert_eq!(
        value(&scene, "objective"),
        Some(crate::GameplayValue::Text("Visit both signal pads".into()))
    );
    travel(&mut scene, Key::S, 88)?;
    travel(&mut scene, Key::A, 34)?;
    assert_eq!(scene.behavior_machine_status(&west).unwrap().0, "Alert");
    assert_eq!(scene.behavior_machine_status(&east).unwrap().0, "Patrol");
    travel(&mut scene, Key::D, 68)?;
    assert_eq!(scene.behavior_machine_status(&east).unwrap().0, "Alert");
    assert_eq!(
        value(&scene, "objective"),
        Some(crate::GameplayValue::Text(
            "Both sentries alerted. Reach the exit.".into()
        ))
    );
    travel(&mut scene, Key::A, 34)?;
    travel(&mut scene, Key::W, 88)?;
    assert_eq!(
        value(&scene, "objective"),
        Some(crate::GameplayValue::Text("Survey complete".into()))
    );
    let restarted = SceneRenderer::new(&project, 0)?;
    assert_eq!(
        restarted.behavior_machine_status(&west).unwrap().0,
        "Patrol"
    );
    assert_eq!(
        restarted.behavior_machine_status(&east).unwrap().0,
        "Patrol"
    );
    Ok(())
}

#[test]
fn state_motor_3d_uses_legacy_moving_support_without_reporting_carry_as_walking() -> Result<()> {
    let project = project(
        json!({
            "type": "entities",
            "entities": [
                {"id": "platform", "name": "Moving platform", "transform": {"scale": [1,0.2,1]}},
                {"id": "player", "name": "Player", "transform": {"translation": [4,0.02,0]}},
                {"id": "floor", "name": "Floor", "transform": {"translation": [4,-0.2,0], "scale": [1,0.2,1]},
                 "components": [{"type": "zeph/box-collider-3d", "version": 1}]},
                {"id": "actor", "name": "Passenger", "transform": {"translation": [0,0.22,0]},
                 "components": [{"type": "zeph/character-motor-3d", "version": 1}]}
            ],
            "character": {
                "actor": "player", "motor": {"jump_enabled": false},
                "colliders": [{"entity": "platform", "motion": {"axis": [1,0,0], "amplitude": 1.55, "period_seconds": 4.0}}]
            }
        }),
        serde_json::to_value(zeph_input::ActionMap::default())?,
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    advance(&mut scene, &mut router, 0..24)?;
    let passenger = scene.spatial_motor_snapshots().unwrap();
    assert!(
        passenger[0].grounded && passenger[0].feet[0] > 0.6,
        "{passenger:?}"
    );
    assert!(
        passenger[0].horizontal_speed < 0.001 && passenger[0].vertical_speed == 0.0,
        "{passenger:?}"
    );
    let player = scene.character_snapshot().unwrap();
    assert_eq!(player.ground, Some("floor"));
    assert!((player.feet[0] - 4.0).abs() < 0.005);
    Ok(())
}
