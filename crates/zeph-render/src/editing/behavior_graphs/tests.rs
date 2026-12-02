use serde_json::{Value, json};

use crate::{BehaviorCondition, SceneRenderer, action_replay::advance_replay_tick};

use super::{super::EditSession, *};

mod migration;

#[test]
fn shared_gameplay_graph_prefab_motion_checks_use_the_current_definition() -> Result<()> {
    let graph = json!({"initial":"Patrol","states":[{"name":"Patrol",
        "motion":{"type":"motor3d","direction":[1,0]}}]});
    let binding = json!({"type":"zeph/behavior-state-machine","version":1,
        "fields":{"graph":"behavior-graph/motor"}});
    let source = json!({
        "version":1,"title":"Track","default_scene":"room",
        "behavior_graphs":{"behavior-graph/motor":graph},
        "scenes":[{"id":"room","title":"Room","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"actor","name":"Actor","components":[
                {"type":"zeph/character-motor-3d","version":1}, binding.clone()
            ]}]}
        }]
    });
    let mut session = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    let invalid = serde_json::from_value(json!({"version":1,"entities":[{
        "id":"broken","name":"Broken","components":[binding]
    }]}))?;
    let before = session.manifest_json()?;
    let error = session
        .execute(EditCommand::DefinePrefab {
            prefab: "broken".into(),
            definition: invalid,
        })
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("requires Character Motor 3D"),
        "{error:#}"
    );
    assert_eq!(session.manifest_json()?, before);

    session.execute(EditCommand::CapturePrefab {
        scene: "room".into(),
        prefab: "unit".into(),
        entities: vec!["actor".into()],
    })?;
    session.execute(EditCommand::InstantiatePrefab {
        scene: "room".into(),
        prefab: "unit".into(),
        instance: "copy".into(),
        parent: None,
        transform: Default::default(),
    })?;
    let id = AssetId::parse("behavior-graph/motor")?;
    let mut hold = session.project().behavior_graphs()[&id].clone();
    hold.states[0].motion = crate::BehaviorMotion::Hold;
    session.execute(EditCommand::SetBehaviorGraph {
        id,
        graph: Box::new(hold),
    })?;
    let scene = session.project().scenes[0].entities().unwrap();
    let member = scene
        .entities
        .iter()
        .find(|entity| scene.prefab_member(&entity.id).is_some())
        .unwrap()
        .id
        .clone();
    session.execute(EditCommand::SetEntityProperty {
        scene: "room".into(),
        entities: vec![member],
        property: EntityPropertyEdit::ComponentPresence {
            component: "zeph/character-motor-3d".into(),
            present: false,
        },
    })?;
    session.execute(EditCommand::ApplyPrefabOverrides {
        scene: "room".into(),
        instance: "copy".into(),
    })?;
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    let member = &reopened.project().prefabs["unit"].entities[0];
    assert!(member.components.behavior_graph_binding().is_some());
    assert!(member.components.character_motor_3d().is_none());
    Ok(())
}

#[test]
fn shared_gameplay_graph_remaps_prefab_sensors_without_rewriting_asset_slots() -> Result<()> {
    let source = json!({
        "version":1,"title":"Relays","default_scene":"room",
        "behavior_graphs":{"behavior-graph/relay":{
            "initial":"Waiting","states":[{"name":"Waiting"},{"name":"Ready"}],
            "transitions":[{"from":"Waiting","to":"Ready","when":{
                "type":"trigger","entity":"signal","phase":"entered"
            }}]
        }},
        "prefabs":{"relay":{"version":1,"entities":[
            {"id":"unit","name":"Unit","components":[
                {"type":"zeph/behavior-state-machine","version":1,"fields":{
                    "graph":"behavior-graph/relay","sensors":{"signal":"pad"}
                }}
            ]},
            {"id":"pad","name":"Pad","components":[
                {"type":"zeph/circle-collider-2d","version":1,"fields":{"sensor":true}}
            ]}
        ]}},
        "scenes":[{"id":"room","title":"Room","projection":"orthographic","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"first","name":"First"},{"id":"second","name":"Second"}],
                "prefab_instances":[{"anchor":"first","prefab":"relay"},{"anchor":"second","prefab":"relay"}]
            }
        }]
    });
    let session = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    let id = AssetId::parse("behavior-graph/relay")?;
    for session in [session, reopened] {
        let project = session.project();
        let scene = project.scenes[0].entities().unwrap();
        assert_eq!(
            project.behavior_graphs()[&id]
                .trigger_references()
                .next()
                .unwrap()
                .0,
            "signal"
        );
        for (actor, machine) in scene.behavior_machines() {
            let (sensor, _) = machine.trigger_references().next().unwrap();
            let actor = scene.prefab_member(actor).unwrap();
            let sensor = scene
                .prefab_member(sensor)
                .expect("binding uses resolved sensor");
            assert_eq!(actor.anchor, sensor.anchor);
            assert_eq!(sensor.source, "pad");
        }
        assert_eq!(scene.behavior_machines().count(), 2);
    }
    Ok(())
}

fn manifest() -> Value {
    let machine = json!({
        "type": "zeph/behavior-state-machine", "version": 1,
        "fields": {"initial": "Waiting", "state_variable": "west_state", "states": [
            {"name": "Waiting"}, {"name": "Ready", "on_enter": [{"variable":"west_ok","value":true}]}
        ], "transitions": [{"from":"Waiting","to":"Ready","when":{"type":"after_ticks","ticks":2}}]}
    });
    let scene = |id: &str| {
        json!({
            "id": id, "title": id, "background": [0,0,0], "geometry": {
                "type":"entities", "gameplay_values":{"west_state":"Initial","east_state":"Initial", "west_ok": false, "east_ok": false},
                "entities":[{"id":"west","name":"West","components":[machine.clone()]}, {"id":"east","name":"East"}]
            }
        })
    };
    json!({"version":1,"title":"Relays","default_scene":"west-room","scenes":[scene("west-room"),scene("east-room")]})
}

#[test]
fn shared_gameplay_graph_edits_update_instances_and_undo_across_scenes() -> Result<()> {
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest())?.as_slice())?;
    let id = AssetId::parse("behavior-graph/relay")?;
    let initial = session.manifest_json()?;
    let share = EditCommand::ShareBehaviorGraph {
        scene: "west-room".into(),
        entity: "west".into(),
        id: id.clone(),
    };
    assert!(session.execute_for_scene(share, "west-room")?.entities);
    let shared = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, shared);
    let graph = session.project().behavior_graphs()[&id].clone();
    let mut binding = BehaviorGraphBinding::identity(id.clone(), &graph)?;
    binding
        .variables
        .insert("west_state".into(), "east_state".into());
    binding.variables.insert("west_ok".into(), "east_ok".into());
    session.execute(EditCommand::SetEntityProperty {
        scene: "east-room".into(),
        entities: vec!["east".into()],
        property: EntityPropertyEdit::BehaviorGraphBinding {
            value: Some(Box::new(binding.clone())),
        },
    })?;
    let bound = session.manifest_json()?;
    let mut invalid = graph.clone();
    invalid.state_variable = Some("different".into());
    let edit = |graph| EditCommand::SetBehaviorGraph {
        id: id.clone(),
        graph: Box::new(graph),
    };
    let history = session.undo_history().len();
    assert!(session.execute(edit(invalid)).is_err());
    let mut motor_action = graph.clone();
    motor_action.states[1].motor_action_on_enter = Some(crate::BehaviorMotorAction::Jump);
    let error = session.execute(edit(motor_action)).unwrap_err();
    assert!(format!("{error:#}").contains("requires Character Motor 3D"));
    assert_eq!(session.manifest_json()?, bound);
    assert_eq!(session.undo_history().len(), history);

    let report = |project: &Project, index: usize, entity: &str| -> Result<_> {
        let mut play = SceneRenderer::new(project, index)?;
        assert_eq!(play.behavior_machine_status(entity).unwrap().0, "Waiting");
        advance_replay_tick(&mut play, 0)?;
        Ok(play.behavior_machine_status(entity).unwrap().0)
    };
    assert_eq!(report(session.project(), 0, "west")?, "Waiting");
    assert_eq!(report(session.project(), 1, "east")?, "Waiting");
    let mut faster = graph.clone();
    faster.transitions[0].when = BehaviorCondition::AfterTicks { ticks: 1 };
    assert!(
        session
            .execute_for_scene(edit(faster), "east-room")?
            .entities
    );
    assert_eq!(report(session.project(), 0, "west")?, "Ready");
    assert_eq!(report(session.project(), 1, "east")?, "Ready");
    let updated = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(report(session.project(), 0, "west")?, "Waiting");
    assert_eq!(report(session.project(), 1, "east")?, "Waiting");
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, updated);
    let reopened = EditSession::read_manifest(updated.as_slice())?;
    assert_eq!(report(reopened.project(), 0, "west")?, "Ready");
    assert_eq!(report(reopened.project(), 1, "east")?, "Ready");
    let mut invalid = binding;
    invalid
        .variables
        .insert("west_state".into(), "east_ok".into());
    assert!(
        session
            .execute(EditCommand::SetEntityProperty {
                scene: "east-room".into(),
                entities: vec!["east".into()],
                property: EntityPropertyEdit::BehaviorGraphBinding {
                    value: Some(Box::new(invalid))
                },
            })
            .is_err()
    );
    assert_eq!(session.manifest_json()?, updated);
    Ok(())
}
