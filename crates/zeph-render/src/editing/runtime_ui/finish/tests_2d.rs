use std::fs;

use serde_json::{Value, json};
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers, Router};
use zeph_ui::Layer;

use super::*;
use crate::{
    SceneRenderer, SensorPhase2d,
    action_replay::advance_replay_tick,
    editing::{EditCommand, EditSession, RuntimeUiStarter},
};

fn source(shape: &str) -> Value {
    json!({
        "version":1,"title":"Finish 2D","default_scene":"main",
        "game_variables":{"finish_status_1":false},
        "scenes":[{
            "id":"main","title":"Main","background":[0,0,0],"projection":"orthographic",
            "geometry":{
                "type":"entities","gameplay_values":{"finish_status":3,"visits":0},
                "sensor_connections":{"marker":[{
                    "event":"entered","variable":"visits",
                    "action":{"type":"add_integer","amount":1}
                }]},
                "entities":[
                    {"id":"actor","name":"Actor","components":[
                        {"type":"zeph/character-body-2d","version":1},
                        {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
                        {"type":"zeph/top-down-movement","version":1}
                    ]},
                    {"id":"marker","name":"Marker","transform":{"translation":[1.5,0,0]},
                        "components":[{"type":shape,"version":1,"fields":{"sensor":true}}]}
                ]
            }
        },{
            "id":"lobby","title":"Lobby","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}
        }]
    })
}

fn command(entity: &str) -> Result<EditCommand> {
    Ok(EditCommand::MakeFinishMarker {
        scene: "main".into(),
        entity: entity.into(),
        document: AssetId::parse("ui/main-finish")?,
        font: AssetId::parse("texture/shaped-ui-font")?,
    })
}

fn install_font(root: &std::path::Path) -> Result<AssetId> {
    let font = AssetId::parse("texture/shaped-ui-font")?;
    let assets = root.join("assets");
    fs::create_dir_all(assets.join("texture"))?;
    fs::write(
        assets.join(font.relative_path()),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../projects/showcase/assets/texture/shaped-ui-font.zasset"
        )),
    )?;
    Ok(font)
}

#[test]
fn finish_marker_2d_is_atomic_and_completes_again_after_restart() -> Result<()> {
    for shape in ["zeph/box-collider-2d", "zeph/circle-collider-2d"] {
        let temp = tempfile::tempdir()?;
        let manifest = temp.path().join("project.json");
        fs::create_dir(temp.path().join("assets"))?;
        fs::write(&manifest, serde_json::to_vec(&source(shape))?)?;
        let mut session = EditSession::load_manifest(&manifest)?;
        let before = session.manifest_json()?;
        let geometry = session.project().scenes[0].entities().unwrap();
        let sensor = geometry.entities[1].components.collider_2d();
        let existing = geometry.sensor_connections["marker"].clone();
        let document = AssetId::parse("ui/main-finish")?;
        let revision = session.revision();

        let error = session.execute(command("marker")?).unwrap_err();
        assert!(format!("{error:#}").contains("Load runtime UI font"));
        assert_eq!(session.revision(), revision);
        assert!(!session.can_undo());
        assert_eq!(session.manifest_json()?, before);
        assert!(session.project().runtime_ui(&document).is_none());

        install_font(temp.path())?;
        let effects = session.execute_for_scene(command("marker")?, "main")?;
        assert!(effects.runtime_ui && effects.entities);
        assert_status_panel(session.project().runtime_ui(&document).unwrap())?;
        let after = session.manifest_json()?;
        let revision = session.revision();
        assert!(session.execute(command("marker")?).is_err());
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, after);
        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.manifest_json()?, before);
        assert!(session.project().runtime_ui(&document).is_none());
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.manifest_json()?, after);
        fs::write(&manifest, after)?;

        let project = Project::load_manifest(&manifest)?;
        let scene = &project.scenes[0];
        let geometry = scene.entities().unwrap();
        assert!(geometry.character.is_none());
        assert_eq!(geometry.entities[1].components.collider_2d(), sensor);
        let connections = &geometry.sensor_connections["marker"];
        assert_eq!(connections[..1], existing);
        assert_eq!(
            connections[1],
            TriggerConnection {
                event: CharacterTriggerPhase::Entered,
                variable: "finish_status_2".into(),
                action: GameplayValueAction::Set {
                    value: GameplayValue::Text(COMPLETE.into()),
                },
                once: true,
                character_2d_only: true,
            }
        );
        assert_eq!(
            scene.hud_gameplay_label(STATUS_LABEL).unwrap().variable,
            "finish_status_2"
        );
        assert_eq!(
            geometry.gameplay_values["finish_status"],
            GameplayValue::Integer(3)
        );
        assert_eq!(
            project.game_variables()["finish_status_1"],
            GameplayValue::Toggle(false)
        );
        let ui = project.runtime_ui(&document).unwrap();
        assert_status_panel(ui)?;
        assert_eq!(ui.startup_layer, Layer::Hud);
        assert!(ui.nodes.iter().any(|node| matches!(
            &node.kind,
            Widget::Button { intent: Intent::HostAction { id } }
                if id.as_str() == "scene/restart"
        )));
        complete_play(&project)?;
        complete_play(&project)?;
    }
    Ok(())
}

fn complete_play(project: &Project) -> Result<()> {
    let mut scene = SceneRenderer::new(project, 0)?;
    let mut router = Router::new(project.input_map())?;
    assert_eq!(
        scene.gameplay_values().unwrap()["finish_status_2"],
        GameplayValue::Text(START.into())
    );
    assert_eq!(
        scene.physics_2d_snapshot().unwrap().bodies[0].position,
        [0.0, 0.0]
    );
    move_right(&mut router)?;
    let mut entered = false;
    for tick in 0..45 {
        scene.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut scene, tick)?;
        if scene
            .physics_2d_snapshot()
            .unwrap()
            .sensor_events
            .iter()
            .any(|event| {
                event.sensor == "marker"
                    && event.body == "actor"
                    && event.phase == SensorPhase2d::Entered
            })
        {
            assert!(!entered);
            entered = true;
        }
        let expected = if entered { COMPLETE } else { START };
        assert_eq!(
            scene.gameplay_values().unwrap()["finish_status_2"],
            GameplayValue::Text(expected.into())
        );
    }
    assert!(entered);
    assert!(scene.physics_2d_snapshot().unwrap().bodies[0].position[0] > 2.5);
    assert_eq!(scene.gameplay_integer("visits"), Some(1));
    Ok(())
}

fn move_right(router: &mut Router) -> Result<()> {
    router.event(Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 1,
        },
        control: Control::Keyboard(Key::D),
        pressed: true,
        modifiers: Modifiers::default(),
    })?;
    Ok(())
}

fn goal_trigger_with_crate(actor_x: f32) -> Result<Project> {
    let temp = tempfile::tempdir()?;
    let manifest = temp.path().join("project.json");
    let mut fixture = source("zeph/box-collider-2d");
    let geometry = &mut fixture["scenes"][0]["geometry"];
    geometry["entities"][0]["transform"] = json!({"translation":[actor_x,0,0]});
    geometry["entities"][1]["components"][0]["fields"]["height"] = json!(2.0);
    geometry["entities"].as_array_mut().unwrap().insert(
        0,
        json!({
            "id":"crate","name":"Crate","transform":{"translation":[1.5,0.5,0]},
            "components":[
                {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.15}},
                {"type":"zeph/rigid-body-2d","version":1,"fields":{"gravity_scale":0}}
            ]
        }),
    );
    fs::write(&manifest, serde_json::to_vec(&fixture)?)?;
    let mut edit = EditSession::load_manifest(&manifest)?;
    edit.execute(EditCommand::AddGoalTrigger {
        scene: "main".into(),
        entity: "marker".into(),
        offers_restart: false,
    })?;
    let saved = edit.manifest_json()?;
    let document: Value = serde_json::from_slice(&saved)?;
    let connections = &document["scenes"][0]["geometry"]["sensor_connections"]["marker"];
    assert_eq!(
        connections[0],
        fixture["scenes"][0]["geometry"]["sensor_connections"]["marker"][0]
    );
    assert_eq!(connections[1]["character_2d_only"], json!(true));
    fs::write(&manifest, saved)?;
    Project::load_manifest(&manifest)
}

#[test]
fn goal_trigger_2d_waits_for_the_character_after_a_rigid_body_enters() -> Result<()> {
    let project = goal_trigger_with_crate(0.0)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    scene.apply_action_input(&router.next_tick())?;
    advance_replay_tick(&mut scene, 0)?;
    let physics = scene.physics_2d_snapshot().unwrap();
    assert_eq!(physics.sensor_events.len(), 1);
    assert_eq!(physics.sensor_events[0].sensor, "marker");
    assert_eq!(physics.sensor_events[0].body, "crate");
    assert_eq!(physics.sensor_events[0].phase, SensorPhase2d::Entered);
    assert_eq!(physics.bodies[1].entity, "actor");
    assert_eq!(physics.bodies[1].position, [0.0, 0.0]);
    assert_eq!(scene.gameplay_integer("visits"), Some(1));
    assert_eq!(
        scene.gameplay_values().unwrap()["finish_status_2"],
        GameplayValue::Text(START.into())
    );

    move_right(&mut router)?;
    let mut entered = false;
    for tick in 1..45 {
        scene.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut scene, tick)?;
        let physics = scene.physics_2d_snapshot().unwrap();
        assert_eq!(physics.bodies[0].entity, "crate");
        assert_eq!(physics.bodies[0].position, [1.5, 0.5]);
        entered |= physics.sensor_events.iter().any(|event| {
            event.sensor == "marker"
                && event.body == "actor"
                && event.phase == SensorPhase2d::Entered
        });
        let status = if entered { "Finished!" } else { START };
        assert_eq!(
            scene.gameplay_values().unwrap()["finish_status_2"],
            GameplayValue::Text(status.into())
        );
    }
    assert!(entered);
    assert_eq!(scene.gameplay_integer("visits"), Some(2));
    Ok(())
}

#[test]
fn goal_trigger_2d_accepts_a_character_entering_on_the_same_tick_as_a_rigid_body() -> Result<()> {
    let project = goal_trigger_with_crate(1.5)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    scene.apply_action_input(&router.next_tick())?;
    advance_replay_tick(&mut scene, 0)?;
    let physics = scene.physics_2d_snapshot().unwrap();
    assert_eq!(physics.sensor_events.len(), 2);
    for (event, body) in physics.sensor_events.iter().zip(["crate", "actor"]) {
        assert_eq!(event.sensor, "marker");
        assert_eq!(event.body, body);
        assert_eq!(event.phase, SensorPhase2d::Entered);
    }
    assert_eq!(scene.gameplay_integer("visits"), Some(2));
    assert_eq!(
        scene.gameplay_values().unwrap()["finish_status_2"],
        GameplayValue::Text("Finished!".into())
    );
    Ok(())
}

#[test]
fn finish_marker_2d_preserves_inherited_ui() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let font = install_font(temp.path())?;
    let manifest = temp.path().join("project.json");
    fs::write(
        &manifest,
        serde_json::to_vec(&source("zeph/box-collider-2d"))?,
    )?;
    let mut session = EditSession::load_manifest(&manifest)?;
    let document = AssetId::parse("ui/lobby-hud")?;
    session.execute(EditCommand::CreateRuntimeUi {
        scene: "lobby".into(),
        document: document.clone(),
        font,
        starter: RuntimeUiStarter::Hud,
    })?;
    session.execute(EditCommand::SetDefaultRuntimeUi {
        source_scene: Some("lobby".into()),
    })?;
    let revision = session.revision();
    let before = session.manifest_json()?;
    assert_eq!(session.project().scenes[0].runtime_ui_id(), Some(&document));
    let error = session.execute(command("marker")?).unwrap_err();
    assert!(format!("{error:#}").contains("already has runtime UI"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}

#[test]
fn finish_marker_2d_rejects_ineligible_targets_without_history() -> Result<()> {
    let temp = tempfile::tempdir()?;
    install_font(temp.path())?;
    let manifest = temp.path().join("project.json");
    let template = source("zeph/box-collider-2d");
    for (case, expected) in [
        ("missing", "Box Collider 2D or Circle Collider 2D"),
        ("unsupported", "Box Collider 2D or Circle Collider 2D"),
        ("solid", "Enable Sensor"),
        ("body", "Choose a fixed entity"),
        ("locked", "Unlock"),
        ("no_actor", "Set up Top-Down Movement"),
        ("full", "connection limit"),
    ] {
        let mut fixture = template.clone();
        let geometry = &mut fixture["scenes"][0]["geometry"];
        match case {
            "missing" | "unsupported" => {
                geometry
                    .as_object_mut()
                    .unwrap()
                    .remove("sensor_connections");
                if case == "missing" {
                    geometry["entities"][1]["components"] = json!([]);
                } else {
                    geometry["entities"][1]["components"][0]["version"] = json!(999);
                }
            }
            "solid" => geometry["entities"][1]["components"][0]["fields"]["sensor"] = json!(false),
            "body" => geometry["entities"][1]["components"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"zeph/character-body-2d","version":1})),
            "locked" => geometry["editor_states"] = json!({"marker":{"locked":true}}),
            "no_actor" => {
                geometry["entities"][0]["components"][0]["fields"] = json!({"enabled":false});
            }
            "full" => {
                geometry["gameplay_values"] = json!({});
                let mut connections = Vec::new();
                for index in 0..MAX_TRIGGER_CONNECTIONS {
                    let name = format!("visit_{index}");
                    geometry["gameplay_values"][&name] = json!(0);
                    connections.push(json!({
                        "event":"entered","variable":name,
                        "action":{"type":"add_integer","amount":1}
                    }));
                }
                geometry["sensor_connections"]["marker"] = json!(connections);
            }
            _ => unreachable!(),
        }
        fs::write(&manifest, serde_json::to_vec(&fixture)?)?;
        let mut session = EditSession::load_manifest(&manifest)?;
        let before = session.manifest_json()?;
        let revision = session.revision();
        let reason = session.project().scenes[0]
            .finish_marker_unavailable("marker")
            .unwrap();
        assert!(reason.contains(expected), "{case}: {reason}");
        let error = session.execute(command("marker")?).unwrap_err();
        assert_eq!(error.to_string(), reason);
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, before);
        assert!(!session.can_undo());
    }
    Ok(())
}
