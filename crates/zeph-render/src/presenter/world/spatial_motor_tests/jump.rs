use zeph_input::{Context, InputFrame};

use super::*;

fn jump_project(initial: &str, source: Option<&str>, enabled: bool) -> Result<Project> {
    let behavior = |action: &str| {
        json!({"type":"zeph/behavior-state-machine","version":1,"fields":{
            "initial":initial,"states":[{"name":"Ready"},{"name":"Launch","motor_action_on_enter":"jump"}],
            "transitions":[
                {"from":"Ready","to":"Launch","when":{"type":"pressed","action":{"named":action}}},
                {"from":"Launch","to":"Ready","when":{"type":"pressed","action":{"named":"ready"}}}
            ]
        }})
    };
    let mut character = json!({"actor":"player","motor":{"jump_enabled":enabled},"colliders":[]});
    if let Some(source) = source {
        character["jump_source"] = json!(source);
    }
    project(
        json!({"type":"entities","character":character,"entities":[
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[20,0.2,20]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"player","name":"Player","transform":{"translation":[0,0.02,0]},
             "components":[behavior("launch")]},
            {"id":"drone","name":"Drone","transform":{"translation":[3,0.02,0]},"components":[
                {"type":"zeph/character-motor-3d","version":1,"fields":{"jump_enabled":true,"jump_speed":4}},
                behavior("drone")
            ]},
            {"id":"disabled","name":"Jump disabled","transform":{"translation":[-3,0.02,0]},"components":[
                {"type":"zeph/character-motor-3d","version":1},
                behavior("drone")
            ]}
        ]}),
        json!({"named_actions":["launch","drone","ready"],"bindings":[
            {"action":{"named":"launch"},"context":"gameplay","control":{"keyboard":"t"}},
            {"action":{"named":"drone"},"context":"gameplay","control":{"keyboard":"y"}},
            {"action":{"named":"ready"},"context":"gameplay","control":{"keyboard":"c"}},
            {"action":"jump","context":"gameplay","control":{"keyboard":"space"}},
            {"action":"reset","context":"gameplay","control":{"keyboard":"r"}},
            {"action":"move_forward","context":"gameplay","control":{"keyboard":"w"}}
        ]}),
    )
}

fn drone<'a>(scene: &'a SceneRenderer, name: &str) -> crate::SpatialMotorSnapshot<'a> {
    scene
        .spatial_motor_snapshots()
        .unwrap()
        .into_iter()
        .find(|actor| actor.entity == name)
        .unwrap()
}

fn key(router: &mut Router, key: Key, down: bool) -> Result<()> {
    router.keyboard_button(key, down, Default::default())
}

#[test]
fn state_entry_jump_is_one_shot_per_actor_and_discards_airborne_requests() -> Result<()> {
    let project = jump_project("Ready", Some("state_machine"), true)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    advance(&mut scene, &mut router, 0..15)?;
    key(&mut router, Key::Space, true)?;
    key(&mut router, Key::W, true)?;
    advance(&mut scene, &mut router, 15..16)?;
    let player = scene.character_snapshot().unwrap();
    assert!(player.grounded && player.feet[2] < -0.02, "{player:?}");
    assert!(drone(&scene, "drone").grounded);
    key(&mut router, Key::W, false)?;

    key(&mut router, Key::T, true)?;
    advance(&mut scene, &mut router, 16..17)?;
    assert_eq!(
        scene.behavior_machine_status("player"),
        Some(("Launch".into(), 0))
    );
    assert!(scene.character_snapshot().unwrap().grounded);
    advance(&mut scene, &mut router, 17..18)?;
    assert!(scene.character_snapshot().unwrap().velocity[1] > 5.5);
    assert!(drone(&scene, "drone").grounded);

    key(&mut router, Key::Y, true)?;
    advance(&mut scene, &mut router, 18..19)?;
    assert!(drone(&scene, "drone").grounded);
    advance(&mut scene, &mut router, 19..20)?;
    assert!((drone(&scene, "drone").vertical_speed - 4.0).abs() < 0.01);
    assert_eq!(
        scene.behavior_machine_status("disabled"),
        Some(("Launch".into(), 1))
    );
    assert!(drone(&scene, "disabled").grounded);

    key(&mut router, Key::T, false)?;
    key(&mut router, Key::C, true)?;
    advance(&mut scene, &mut router, 20..21)?;
    key(&mut router, Key::C, false)?;
    key(&mut router, Key::T, true)?;
    advance(&mut scene, &mut router, 21..22)?;
    let rising = scene.character_snapshot().unwrap().velocity[1];
    advance(&mut scene, &mut router, 22..23)?;
    assert!(scene.character_snapshot().unwrap().velocity[1] < rising);
    advance(&mut scene, &mut router, 23..95)?;
    assert!(scene.character_snapshot().unwrap().grounded);
    assert!(drone(&scene, "drone").grounded);
    assert_eq!(scene.behavior_machine_status("player").unwrap().0, "Launch");

    key(&mut router, Key::T, false)?;
    key(&mut router, Key::C, true)?;
    advance(&mut scene, &mut router, 95..96)?;
    key(&mut router, Key::T, true)?;
    advance(&mut scene, &mut router, 96..98)?;
    assert!(scene.character_snapshot().unwrap().velocity[1] > 5.5);
    assert!(drone(&scene, "drone").grounded);
    Ok(())
}

#[test]
fn queued_jump_respects_reset_and_runs_on_input_capture_ticks_that_simulate() -> Result<()> {
    let project = jump_project("Ready", Some("state_machine"), true)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    advance(&mut scene, &mut router, 0..15)?;
    key(&mut router, Key::T, true)?;
    advance(&mut scene, &mut router, 15..16)?;
    key(&mut router, Key::R, true)?;
    advance(&mut scene, &mut router, 16..18)?;
    let player = scene.character_snapshot().unwrap();
    assert!(player.grounded && player.respawns == 1, "{player:?}");

    key(&mut router, Key::R, false)?;
    key(&mut router, Key::T, false)?;
    key(&mut router, Key::C, true)?;
    advance(&mut scene, &mut router, 18..19)?;
    key(&mut router, Key::C, false)?;
    key(&mut router, Key::T, true)?;
    key(&mut router, Key::R, true)?;
    advance(&mut scene, &mut router, 19..21)?;
    let player = scene.character_snapshot().unwrap();
    assert!(player.grounded && player.respawns == 2, "{player:?}");
    assert_eq!(scene.behavior_machine_status("player").unwrap().0, "Launch");

    key(&mut router, Key::T, false)?;
    key(&mut router, Key::C, true)?;
    advance(&mut scene, &mut router, 21..22)?;
    key(&mut router, Key::T, true)?;
    key(&mut router, Key::Y, true)?;
    advance(&mut scene, &mut router, 22..23)?;
    scene.apply_action_input(&InputFrame {
        context: Context::Menu,
        ..InputFrame::default()
    })?;
    advance_replay_tick(&mut scene, 23)?;
    assert_eq!(scene.behavior_machine_status("player").unwrap().0, "Launch");
    assert_eq!(scene.behavior_machine_status("drone").unwrap().0, "Launch");
    assert!(scene.character_snapshot().unwrap().velocity[1] > 5.5);
    assert!((drone(&scene, "drone").vertical_speed - 4.0).abs() < 0.01);
    Ok(())
}

#[test]
fn initial_state_jump_fires_on_first_motor_tick_after_play_and_restart() -> Result<()> {
    let project = jump_project("Launch", Some("state_machine"), true)?;
    let mut router = Router::new(project.input_map())?;
    for _ in 0..2 {
        let mut scene = SceneRenderer::new(&project, 0)?;
        assert!(scene.character_snapshot().unwrap().grounded);
        assert!(drone(&scene, "drone").grounded);
        advance(&mut scene, &mut router, 0..1)?;
        assert!(scene.character_snapshot().unwrap().velocity[1] > 5.5);
        assert!((drone(&scene, "drone").vertical_speed - 4.0).abs() < 0.01);
        assert!(drone(&scene, "disabled").grounded);
        advance(&mut scene, &mut router, 1..90)?;
        assert!(scene.character_snapshot().unwrap().grounded);
        assert!(drone(&scene, "drone").grounded);
    }
    Ok(())
}

#[test]
fn controller_retains_input_jump_by_default_and_respects_disabled_jump() -> Result<()> {
    for (source, enabled) in [(None, true), (Some("state_machine"), false)] {
        let project = jump_project("Ready", source, enabled)?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        let mut router = Router::new(project.input_map())?;
        advance(&mut scene, &mut router, 0..15)?;
        key(&mut router, Key::T, true)?;
        advance(&mut scene, &mut router, 15..17)?;
        assert_eq!(scene.behavior_machine_status("player").unwrap().0, "Launch");
        assert!(scene.character_snapshot().unwrap().grounded);
        key(&mut router, Key::Space, true)?;
        advance(&mut scene, &mut router, 17..18)?;
        assert_eq!(scene.character_snapshot().unwrap().grounded, !enabled);
    }
    Ok(())
}
