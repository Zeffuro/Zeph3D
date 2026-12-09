use anyhow::{Result, bail};
use serde_json::{Value, json};
use zeph_input::{Control, Device, DeviceKind, Event, Key, Router};

use super::CharacterTriggerPhase::{Entered, Exited, Interacted};
use crate::{
    GameplayValue, GameplayValueAction, Project, SceneRenderer, TriggerConnection,
    editing::{EditCommand, EditSession},
};

fn track() -> Result<EditSession> {
    let manifest = json!({
        "version":1,"title":"Trigger course","default_scene":"course",
        "collision_layers":[
            {"id":"world/trigger","name":"Triggers"},
            {"id":"world/ignored","name":"Ignored"}
        ],
        "scenes":[{
            "id":"course","title":"Course","background":[0,0,0],"geometry":{
                "type":"entities",
                "entities":[
                    {"id":"actor","name":"Player","transform":{"translation":[0,0.02,0]}},
                    {"id":"floor","name":"Floor","transform":{"translation":[0,-0.25,0],"scale":[6,0.25,2]}},
                    {"id":"checkpoint","name":"Checkpoint","transform":{"translation":[1.5,0.8,0],"scale":[0.25,0.8,0.8]}},
                    {"id":"pickup","name":"Pickup","transform":{"translation":[1.5,0.8,0],"scale":[0.25,0.8,0.8]}},
                    {"id":"ignored","name":"Ignored","transform":{"translation":[1.5,0.8,0],"scale":[0.25,0.8,0.8]}},
                    {"id":"button","name":"Button","transform":{"translation":[1.65,0.8,0]}},
                    {"id":"spawn","name":"Spawn","transform":{"translation":[0,0.02,0]}},
                    {"id":"wall","name":"Wall","transform":{"translation":[4,0.8,0],"scale":[0.1,0.8,2]}}
                ],
                "character":{"actor":"actor","collision":{"triggers":["world/trigger"]},"colliders":[
                    {"entity":"floor"},
                    {"entity":"checkpoint","trigger":true,"membership":["world/trigger"]},
                    {"entity":"pickup","trigger":true,"membership":["world/trigger"]},
                    {"entity":"ignored","trigger":true,"membership":["world/ignored"]},
                    {"entity":"wall"}
                ],"checkpoints":[{"entity":"button","spawn":"spawn"}]}
            }
        }]
    });
    EditSession::read_manifest(manifest.to_string().as_bytes())
}

fn key(router: &mut Router, key: Key, pressed: bool) -> Result<()> {
    router.event(Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 0,
        },
        control: Control::Keyboard(key),
        pressed,
        modifiers: Default::default(),
    })
}

#[test]
fn trigger_connections_survive_undo_reload_and_run_on_character_edges() -> Result<()> {
    let mut session = track()?;
    for (name, value) in [
        ("score", GameplayValue::Integer(i32::MAX - 1)),
        ("inside", GameplayValue::Toggle(false)),
        ("message", GameplayValue::Text("Waiting".into())),
    ] {
        session.execute(EditCommand::SetGameplayValue {
            scene: "course".into(),
            name: name.into(),
            value: Some(value),
        })?;
    }
    let mut character = session.project().scenes[0]
        .entities()
        .unwrap()
        .character
        .clone()
        .unwrap();
    character.colliders[1].connections = vec![
        TriggerConnection {
            event: Entered,
            variable: "score".into(),
            action: GameplayValueAction::AddInteger { amount: 5 },
            once: true,
            character_2d_only: false,
        },
        TriggerConnection {
            event: Entered,
            variable: "inside".into(),
            action: GameplayValueAction::Set {
                value: GameplayValue::Toggle(true),
            },
            once: false,
            character_2d_only: false,
        },
        TriggerConnection {
            event: Exited,
            variable: "inside".into(),
            action: GameplayValueAction::Set {
                value: GameplayValue::Toggle(false),
            },
            once: false,
            character_2d_only: false,
        },
        TriggerConnection {
            event: Interacted,
            variable: "message".into(),
            action: GameplayValueAction::Set {
                value: GameplayValue::Text("Activated".into()),
            },
            once: false,
            character_2d_only: false,
        },
    ];
    let edit = |character| EditCommand::SetCharacter {
        scene: "course".into(),
        character: Some(Box::new(character)),
    };
    let before = session.manifest_json()?;
    let mut bad = character.clone();
    let duplicate = bad.colliders[1].connections[0].clone();
    bad.colliders[1].connections.push(duplicate);
    assert!(session.execute(edit(bad)).is_err());
    assert_eq!(session.manifest_json()?, before);
    session.execute(edit(character))?;
    let after = session.manifest_json()?;
    let error = session
        .execute(EditCommand::SetGameplayValue {
            scene: "course".into(),
            name: "inside".into(),
            value: None,
        })
        .unwrap_err();
    assert!(error.to_string().contains("Disconnect gameplay variable"));
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, after);
    let project = Project::read_manifest(after.as_slice())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    key(&mut router, Key::D, true)?;
    let mut edges = Vec::new();
    let mut interacting = false;
    for _ in 0..90 {
        scene.apply_input(&router.next_tick().players[0])?;
        if interacting {
            key(&mut router, Key::E, false)?;
            interacting = false;
        }
        let snapshot = scene.character_snapshot().unwrap();
        let values = scene.gameplay_values().unwrap();
        for event in snapshot
            .trigger_events
            .iter()
            .filter(|event| event.trigger.as_ref() == "checkpoint")
        {
            edges.push(event.phase);
            match event.phase {
                Entered => {
                    assert_eq!(values["inside"], GameplayValue::Toggle(true));
                    assert_eq!(values["score"], GameplayValue::Integer(i32::MAX));
                    key(&mut router, Key::E, true)?;
                    interacting = true;
                }
                Exited => assert_eq!(values["inside"], GameplayValue::Toggle(false)),
                Interacted => {
                    assert_eq!(values["message"], GameplayValue::Text("Activated".into()))
                }
            }
        }
    }
    assert_eq!(edges, [Entered, Interacted, Exited]);
    let restarted = SceneRenderer::new(&project, 0)?;
    assert_eq!(restarted.gameplay_integer("score"), Some(i32::MAX - 1));
    assert_eq!(
        restarted.gameplay_values().unwrap()["message"],
        GameplayValue::Text("Waiting".into())
    );
    Ok(())
}

#[test]
fn character_trigger_edges_respect_named_masks_and_preserve_solid_contacts() -> Result<()> {
    let mut session = track()?;
    for pass in 0..2 {
        if pass > 0 {
            let mut layers = session.project().collision_layers().to_vec();
            layers.reverse();
            session.execute(EditCommand::SetCollisionLayers { layers })?;
            session = EditSession::read_manifest(session.manifest_json()?.as_slice())?;
        }
        let project: &Project = session.project();
        let mut scene = SceneRenderer::new(project, 0)?;
        let mut router = Router::new(project.input_map())?;
        key(&mut router, Key::D, true)?;
        let mut edges = Vec::new();
        let mut interact = false;
        for _ in 0..90 {
            scene.apply_input(&router.next_tick().players[0])?;
            let sample = scene.character_snapshot().unwrap();
            let entered = sample
                .trigger_events
                .iter()
                .any(|event| event.phase == Entered);
            for event in sample.trigger_events {
                edges.push((event.trigger.to_string(), event.phase));
            }
            if interact {
                key(&mut router, Key::E, false)?;
            }
            if entered {
                assert_eq!(sample.overlapping_triggers, ["checkpoint", "pickup"]);
                key(&mut router, Key::E, true)?;
                interact = true;
            } else {
                interact = false;
            }
        }
        let snapshot = scene.character_snapshot().unwrap();
        assert_eq!(
            edges
                .iter()
                .map(|(id, phase)| (id.as_str(), *phase))
                .collect::<Vec<_>>(),
            [
                ("checkpoint", Entered),
                ("pickup", Entered),
                ("checkpoint", Interacted),
                ("pickup", Interacted),
                ("checkpoint", Exited),
                ("pickup", Exited),
            ]
        );
        assert!(
            snapshot.feet[0] > 3.4 && snapshot.feet[0] < 3.9,
            "{snapshot:?}"
        );
        assert_eq!(snapshot.ground, Some("floor"));
        assert_eq!(snapshot.last_interaction, Some("button"));
        assert!(snapshot.overlapping_triggers.is_empty());
    }
    Ok(())
}

#[test]
fn character_trigger_at_auto_respawn_enters_without_consuming_interact() -> Result<()> {
    let mut manifest: Value = serde_json::from_slice(&track()?.manifest_json()?)?;
    let geometry = &mut manifest["scenes"][0]["geometry"];
    geometry["entities"][2]["transform"]["translation"] = json!([0, 0.8, 0]);
    geometry["character"]["respawn"] = json!({"kill_plane": -0.8});
    let bytes = serde_json::to_vec(&manifest)?;
    let project = Project::read_manifest(bytes.as_slice())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    key(&mut router, Key::W, true)?;
    for _ in 0..120 {
        key(&mut router, Key::E, true)?;
        key(&mut router, Key::E, false)?;
        let input = &router.next_tick().players[0];
        assert!(input.pressed(zeph_input::Action::Interact));
        scene.apply_input(input)?;
        let snapshot = scene.character_snapshot().unwrap();
        if snapshot.respawns > 0 {
            assert_eq!(snapshot.overlapping_triggers, ["checkpoint"]);
            let [event] = snapshot.trigger_events else {
                bail!("Expected one trigger entry at respawn: {snapshot:?}");
            };
            assert_eq!(event.trigger.as_ref(), "checkpoint");
            assert_eq!(event.phase, Entered);
            return Ok(());
        }
    }
    bail!("Character never fell through the kill plane");
}
