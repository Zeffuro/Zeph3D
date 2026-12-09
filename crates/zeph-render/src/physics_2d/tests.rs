use anyhow::Result;
use glam::Vec2;
use serde_json::{Value, json};
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers, Router};

use crate::{
    CharacterTriggerPhase, GameplayValue, GameplayValueAction, Project, SceneRenderer,
    TriggerConnection,
    action_replay::advance_replay_tick,
    components::{BOX_COLLIDER_2D_ID, CIRCLE_COLLIDER_2D_ID},
    editing::{CameraProjection, EditCommand, EditSession, EntityPropertyEdit},
};

use super::SensorPhase2d;

fn project() -> Value {
    json!({"version":1,"title":"XY","default_scene":"main","scenes":[{
        "id":"main","title":"Main","background":[0,0,0],"projection":"orthographic",
        "geometry":{"type":"entities","entities":[
            {"id":"group","name":"Group","transform":{"translation":[0,-0.2,0.1],"rotation_degrees":[0,0,45]}},
            {"id":"actor","name":"Walker","parent":"group","components":[
                {"type":"zeph/character-body-2d","version":1},
                {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.25}},
                {"type":"zeph/top-down-movement","version":1}
            ]},
            {"id":"visual","name":"Visual","parent":"actor","visual":{"type":"cube"},"transform":{"scale":[0.2,0.2,0.2]}},
            {"id":"wall","name":"Wall","transform":{"translation":[1,0,0]},"components":[
                {"type":"zeph/box-collider-2d","version":1,"fields":{"width":0.5,"height":3.0}}
            ]},
            {"id":"sensor","name":"Sensor","transform":{"translation":[0.48,0.75,0]},"components":[
                {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.22,"sensor":true}}
            ]}
        ]}
    }]})
}

fn button(key: Key, pressed: bool) -> Event {
    Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 1,
        },
        control: Control::Keyboard(key),
        pressed,
        modifiers: Modifiers::default(),
    }
}

#[test]
fn hierarchy_2d_character_slides_through_a_sensor_and_keeps_authored_local_pose() -> Result<()> {
    let source = project();
    let project = Project::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    assert!(project.scenes[0].uses_action_input());
    assert!(
        SceneRenderer::authored(&project, 0)?
            .physics_2d_snapshot()
            .is_none()
    );
    let mut active = SceneRenderer::new(&project, 0)?;
    assert!(active.has_fixed_actor_input());
    let mut router = Router::new(project.input_map())?;
    router.event(button(Key::D, true))?;
    let original = active.physics_2d_snapshot().unwrap().bodies[0].position;
    assert_eq!(original, [0.0, -0.2]);
    let mut transitions = Vec::new();
    for tick in 0..48 {
        if tick == 15 {
            router.event(button(Key::W, true))?;
        }
        active.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut active, tick)?;
        let physics = active.physics_2d_snapshot().unwrap();
        let body = &physics.bodies[0];
        assert_eq!(body.entity, "actor");
        assert!(body.position[0] <= 0.5);
        if tick == 14 {
            assert!((0.48..0.5).contains(&body.position[0]));
            assert!((body.position[1] - original[1]).abs() < 1e-5);
        }
        if tick == 47 {
            assert!(body.position[1] > 0.95, "{:?}", body.position);
        }
        transitions.extend_from_slice(physics.sensor_events);
    }
    assert_eq!(transitions.len(), 2, "{transitions:?}");
    for (event, phase) in transitions
        .iter()
        .zip([SensorPhase2d::Entered, SensorPhase2d::Exited])
    {
        assert_eq!(
            (event.sensor.as_str(), event.body.as_str(), event.phase),
            ("sensor", "actor", phase)
        );
    }
    assert_eq!(
        project.scenes[0].entities().unwrap().entities[1]
            .transform
            .local()
            .translation
            .truncate(),
        Vec2::ZERO,
    );
    assert_eq!(
        SceneRenderer::new(&project, 0)?
            .physics_2d_snapshot()
            .unwrap()
            .bodies[0]
            .position,
        original
    );
    Ok(())
}

#[test]
fn edited_2d_shapes_and_scene_projection_are_validated_without_mutating_history() -> Result<()> {
    let mut source = project();
    source["scenes"][0]["geometry"]["entities"][0]["transform"]["scale"] = json!([2, 1, 1]);
    let Err(error) = Project::read_manifest(serde_json::to_vec(&source)?.as_slice()) else {
        panic!("a nonuniform parent cannot scale a circle");
    };
    assert!(format!("{error:#}").contains("circle's world X and Y scale equal"));
    let mut edit = EditSession::read_manifest(serde_json::to_vec(&project())?.as_slice())?;
    let before = edit.manifest_json()?;
    assert!(
        edit.execute(EditCommand::SetSceneProjection {
            scene: "main".into(),
            projection: CameraProjection::Perspective
        })
        .is_err()
    );
    assert_eq!(edit.manifest_json()?, before);
    Ok(())
}

#[test]
fn default_collider_placement_matches_component_edits() -> Result<()> {
    let mut source = project();
    let entities = &mut source["scenes"][0]["geometry"]["entities"];
    entities[3]["components"] = json!([]);
    entities[3]["transform"]["scale"] = json!([2, 1, 1]);
    let bytes = serde_json::to_vec(&source)?;
    let project = Project::read_manifest(bytes.as_slice())?;
    let scene = project.scenes[0].entities().unwrap();
    let mut edit = EditSession::read_manifest(bytes.as_slice())?;
    let add = |entity: &str, component: &str| EditCommand::SetEntityProperty {
        scene: "main".into(),
        entities: vec![entity.into()],
        property: EntityPropertyEdit::ComponentPresence {
            component: component.into(),
            present: true,
        },
    };
    let lookup = |id: &str| scene.entities.iter().find(|row| row.id == id);
    for (entity, component, reason) in [
        (
            "wall",
            CIRCLE_COLLIDER_2D_ID,
            "circle's world X and Y scale equal",
        ),
        ("visual", BOX_COLLIDER_2D_ID, "needs a fixed parent"),
    ] {
        let preview = scene
            .validate_default_collider_2d_placement(lookup(entity).unwrap(), component, lookup)
            .unwrap_err();
        let Err(error) = edit.execute(add(entity, component)) else {
            panic!("invalid collider placement succeeded");
        };
        assert!(format!("{preview:#}").contains(reason));
        assert!(format!("{error:#}").contains(reason));
    }
    scene.validate_default_collider_2d_placement(
        lookup("wall").unwrap(),
        BOX_COLLIDER_2D_ID,
        lookup,
    )?;
    edit.execute(add("wall", BOX_COLLIDER_2D_ID))?;
    Ok(())
}

#[test]
fn physics_2d_uses_the_same_fixed_or_follow_camera_as_other_entities() -> Result<()> {
    let mut source = project();
    for follow in [false, true] {
        let motion = if follow {
            json!({"camera":{"type":"follow","follow":"actor","offset":[0,0,5],"position_damping":0}})
        } else {
            json!({})
        };
        source["scenes"][0]["cameras"] = json!({
            "views":[{
                "id":"camera","name":"Camera","pose":{
                    "target":[0,0,0],"yaw":0,"pitch":0,"distance":5,
                    "projection":"orthographic","orthographic_depth":0,"orthographic_height":3
                }
            }],
            "play":"camera","motion":motion
        });
        let project = Project::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
        let scene = &project.scenes[0];
        let camera = scene.play_camera_view().unwrap();
        let mut renderer = SceneRenderer::new(&project, 0)?;
        let mut router = Router::new(project.input_map())?;
        router.event(button(Key::A, true))?;
        for tick in 0..15 {
            renderer.apply_action_input(&router.next_tick())?;
            advance_replay_tick(&mut renderer, tick)?;
        }
        let state = renderer.physics_2d_snapshot().unwrap();
        let position = Vec2::from_array(state.bodies[0].position);
        assert!((position.x + 1.0).abs() < 1e-5);
        let eye = renderer.sampled_camera(scene, camera)?.eye();
        let actual = Vec2::new(eye[0], eye[1]);
        let expected = if follow { position } else { Vec2::ZERO };
        assert!(actual.distance(expected) < 1e-5, "{eye:?}");
    }
    Ok(())
}

#[test]
fn hierarchy_2d_sensor_actions_fire_on_edges_and_rearm_on_restart() -> Result<()> {
    let mut source = project();
    let geometry = &mut source["scenes"][0]["geometry"];
    geometry["gameplay_values"] = json!({"hits":0,"exits":0,"status":"Find the goal"});
    geometry["sensor_connections"] = json!({"sensor":[
        {"event":"entered","variable":"hits","action":{"type":"add_integer","amount":1},"once":true},
        {"event":"exited","variable":"exits","action":{"type":"add_integer","amount":1}},
        {"event":"entered","variable":"status","action":{"type":"set","value":"Goal reached"}}
    ]});
    for enabled in [true, false, true] {
        let mut document = source.clone();
        document["scenes"][0]["geometry"]["entities"][4]["components"][0]["fields"]["sensor"] =
            json!(enabled);
        let project = Project::read_manifest(serde_json::to_vec(&document)?.as_slice())?;
        let mut renderer = SceneRenderer::new(&project, 0)?;
        let mut router = Router::new(project.input_map())?;
        assert_eq!(renderer.gameplay_integer("hits"), Some(0));
        assert_eq!(
            renderer.gameplay_values().unwrap()["status"],
            GameplayValue::Text("Find the goal".into())
        );
        router.event(button(Key::D, true))?;
        for tick in 0..90 {
            if tick == 15 {
                router.event(button(Key::W, true))?;
            }
            if tick == 48 {
                router.event(button(Key::W, false))?;
                router.event(button(Key::S, true))?;
            }
            renderer.apply_action_input(&router.next_tick())?;
            advance_replay_tick(&mut renderer, tick)?;
        }
        assert_eq!(renderer.gameplay_integer("hits"), Some(i32::from(enabled)));
        assert_eq!(
            renderer.gameplay_integer("exits"),
            Some(2 * i32::from(enabled))
        );
        let expected = if enabled {
            "Goal reached"
        } else {
            "Find the goal"
        };
        assert_eq!(
            renderer.gameplay_values().unwrap()["status"],
            GameplayValue::Text(expected.into())
        );
    }
    Ok(())
}

#[test]
fn hierarchy_2d_sensor_connection_edits_preserve_identity_and_undo() -> Result<()> {
    let mut source = project();
    source["scenes"][0]["geometry"]["gameplay_values"] = json!({"goal":false});
    let mut edit = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    let bind = |entity: &str, event| EditCommand::SetSensorConnections2d {
        scene: "main".into(),
        entity: entity.into(),
        connections: vec![TriggerConnection {
            event,
            variable: "goal".into(),
            action: GameplayValueAction::Set {
                value: GameplayValue::Toggle(true),
            },
            once: true,
            character_2d_only: false,
        }],
    };
    let before = edit.manifest_json()?;
    assert!(
        edit.execute(bind("visual", CharacterTriggerPhase::Entered))
            .is_err()
    );
    assert!(
        edit.execute(bind("sensor", CharacterTriggerPhase::Interacted))
            .is_err()
    );
    assert_eq!(edit.manifest_json()?, before);
    edit.execute(bind("sensor", CharacterTriggerPhase::Entered))?;
    let after = edit.manifest_json()?;
    assert!(
        edit.execute(EditCommand::SetGameplayValue {
            scene: "main".into(),
            name: "goal".into(),
            value: None,
        })
        .is_err()
    );
    let clipboard = edit.copy_entities("main", &["sensor".into()])?;
    let clipboard = crate::EntityClipboard::from_text(&clipboard.to_text()?)?;
    edit.execute(EditCommand::PasteEntities {
        scene: "main".into(),
        clipboard: Box::new(clipboard),
        parent: None,
    })?;
    let scene = edit.project().scenes[0].entities().unwrap();
    assert_eq!(
        scene.sensor_connections["sensor"],
        scene.sensor_connections["sensor-copy"]
    );
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.manifest_json()?, after);
    edit.execute(EditCommand::SetEntityProperty {
        scene: "main".into(),
        entities: vec!["sensor".into()],
        property: EntityPropertyEdit::ComponentPresence {
            component: crate::components::CIRCLE_COLLIDER_2D_ID.into(),
            present: false,
        },
    })?;
    assert!(
        edit.project().scenes[0]
            .entities()
            .unwrap()
            .sensor_connections
            .is_empty()
    );
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.manifest_json()?, after);
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.manifest_json()?, before);
    Ok(())
}

#[test]
fn hierarchy_2d_sensor_connections_follow_a_reverted_collider_override() -> Result<()> {
    let mut source = project();
    source["scenes"][0]["geometry"]["gameplay_values"] = json!({"goal":false});
    let mut edit = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    edit.execute(EditCommand::CapturePrefab {
        scene: "main".into(),
        prefab: "marker".into(),
        entities: vec!["visual".into()],
    })?;
    edit.execute(EditCommand::InstantiatePrefab {
        scene: "main".into(),
        prefab: "marker".into(),
        instance: "goal-marker".into(),
        parent: None,
        transform: Default::default(),
    })?;
    let scene = edit.project().scenes[0].entities().unwrap();
    let entity = scene
        .entities
        .iter()
        .find(|entity| scene.prefab_member(&entity.id).is_some())
        .unwrap()
        .id
        .clone();
    let set = |property| EditCommand::SetEntityProperty {
        scene: "main".into(),
        entities: vec![entity.clone()],
        property,
    };
    let component = crate::components::CIRCLE_COLLIDER_2D_ID;
    edit.execute(set(EntityPropertyEdit::ComponentPresence {
        component: component.into(),
        present: true,
    }))?;
    edit.execute(set(EntityPropertyEdit::Component {
        component: component.into(),
        property: "sensor".into(),
        value: Some(crate::components::ComponentValue::Bool(true)),
    }))?;
    edit.execute(EditCommand::SetSensorConnections2d {
        scene: "main".into(),
        entity: entity.clone(),
        connections: vec![TriggerConnection {
            event: CharacterTriggerPhase::Entered,
            variable: "goal".into(),
            action: GameplayValueAction::Set {
                value: GameplayValue::Toggle(true),
            },
            once: true,
            character_2d_only: false,
        }],
    })?;
    let saved = edit.manifest_json()?;
    EditSession::read_manifest(saved.as_slice())?;
    edit.execute(EditCommand::RevertPrefabOverrides {
        scene: "main".into(),
        instance: "goal-marker".into(),
        entity: Some(entity),
    })?;
    assert!(
        edit.project().scenes[0]
            .entities()
            .unwrap()
            .sensor_connections
            .is_empty()
    );
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.manifest_json()?, saved);
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn physics_2d_sensor_can_complete_a_scripted_goal_and_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets/script");
    std::fs::create_dir_all(&assets)?;
    std::fs::write(
        assets.join("reach-goal.luau"),
        r#"
        return function(_, _, _, _, gameplay)
            for _, event in ipairs(gameplay.triggers) do
                if event.trigger == "sensor" and event.phase == "entered" then
                    return {}, {integers = {finished = 1}}
                end
            end
            return {}
        end
        "#,
    )?;
    let mut document = project();
    let geometry = &mut document["scenes"][0]["geometry"];
    geometry["gameplay_integers"] = json!({"finished":0});
    geometry["entities"].as_array_mut().unwrap().push(json!({
        "id":"goal-rule","name":"Goal Rule","components":[
            {"type":"zeph/luau-script","version":1,"fields":{"source":"script/reach-goal"}}
        ]
    }));
    std::fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&document)?,
    )?;
    let project = Project::load(root.path())?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    assert_eq!(renderer.gameplay_integer("finished"), Some(0));
    router.event(button(Key::D, true))?;
    for tick in 0..50 {
        if tick == 16 {
            router.event(button(Key::W, true))?;
        }
        renderer.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut renderer, tick)?;
    }
    assert_eq!(renderer.entity_script_fault("goal-rule"), None);
    assert_eq!(renderer.gameplay_integer("finished"), Some(1));
    assert_eq!(
        SceneRenderer::new(&project, 0)?.gameplay_integer("finished"),
        Some(0),
    );
    Ok(())
}
