use super::*;
use crate::CharacterTriggerPhase;

const ID: &str = "behavior-graph/relay";
const COMPONENT: &str = "zeph/behavior-state-machine";

fn project_manifest() -> Value {
    let binding = |sensor: &str, prefix: &str| {
        json!({
            "type": COMPONENT, "version": 1, "required": false,
            "fields": {
                "graph": ID,
                "sensors": {"old_signal": sensor},
                "variables": {
                    "status": format!("{prefix}_enabled"),
                    "obsolete": format!("{prefix}_obsolete")
                }
            }
        })
    };
    let pad = |id: &str| {
        json!({"id": id, "name": id, "components": [
            {"type": "zeph/circle-collider-2d", "version": 1, "fields": {"sensor": true}}
        ]})
    };
    let override_for =
        |sensor, prefix| json!({"components": {(COMPONENT): binding(sensor, prefix)}});
    json!({
        "version": 1, "title": "Relay migrations", "default_scene": "linked",
        "behavior_graphs": {(ID): {
            "initial": "Waiting",
            "states": [
                {"name": "Waiting", "on_enter": [{"variable": "obsolete", "value": false}]},
                {"name": "Ready", "on_enter": [{"variable": "status", "value": true}]}
            ],
            "transitions": [{"from": "Waiting", "to": "Ready", "when": {
                "type": "trigger", "entity": "old_signal", "phase": "entered"
            }}]
        }},
        "prefabs": {
            "relay": {"version": 1, "entities": [
                {"id": "mover", "name": "Mover", "components": [binding("old-pad", "base")]},
                pad("old-pad"),
                pad("new-pad")
            ]},
            "group": {"version": 1, "entities": [{"id": "nested", "name": "Nested"}],
                "instances": [{"anchor": "nested", "prefab": "relay"}]
            }
        },
        "recipes": {"relay-recipe": {
            "version": 1, "revision": 1, "title": "Relay Recipe", "prefab": "group"
        }},
        "scenes": [
            {"id": "linked", "title": "Linked", "projection": "orthographic", "background": [0,0,0],
                "geometry": {"type": "entities", "entities": [
                    {"id": "inherited", "name": "Inherited"},
                    {"id": "patched", "name": "Patched"},
                    pad("patch-old"), pad("patch-new")
                ], "prefab_instances": [
                    {"anchor": "inherited", "prefab": "group"},
                    {"anchor": "patched", "prefab": "group", "overrides": {
                        "nested/mover": override_for("patch-old", "patch")
                    }, "recipe": {
                        "recipe": "relay-recipe", "version": 1, "revision": 1, "parameters": {},
                        "generated": {"nested/mover": override_for("patch-old", "patch")}
                    }}
                ], "gameplay_values": {
                    "base_enabled": false, "base_obsolete": false, "base_count": 0, "base_desc": "",
                    "patch_enabled": false, "patch_obsolete": false, "patch_count": 0, "patch_desc": ""
                }}
            },
            {"id": "direct", "title": "Direct", "projection": "orthographic", "background": [0,0,0],
                "geometry": {"type": "entities", "entities": [
                    {"id": "east", "name": "East", "components": [binding("east-old", "east")]},
                    pad("east-old"), pad("east-new")
                ], "gameplay_values": {
                    "east_enabled": false, "east_obsolete": false, "east_count": 0, "east_desc": ""
                }}
            }
        ]
    })
}

fn migrated_graph() -> Result<BehaviorStateMachine> {
    Ok(serde_json::from_value(json!({
        "initial": "Waiting",
        "states": [{"name": "Waiting"}, {"name": "Ready", "on_enter": [
            {"variable": "status", "value": 2}, {"variable": "added", "value": "Ready"}
        ]}],
        "transitions": [{"from": "Waiting", "to": "Ready", "when": {
            "type": "trigger", "entity": "new_signal", "phase": "entered"
        }}]
    }))?)
}

#[test]
fn shared_gameplay_graph_migration_moves_authored_bindings_and_rebuilds_inherited_members()
-> Result<()> {
    let id = AssetId::parse(ID)?;
    let mut session =
        EditSession::read_manifest(serde_json::to_vec(&project_manifest())?.as_slice())?;
    let owners = session.project().behavior_graph_bindings(&id);
    assert_eq!(owners.len(), 4);
    let bindings: Vec<_> = owners
        .keys()
        .map(|owner| {
            let (sensor, prefix) = match owner {
                BehaviorGraphOwner::SceneEntity { scene, entity } => {
                    assert_eq!((scene.as_str(), entity.as_str()), ("direct", "east"));
                    ("east-new", "east")
                }
                BehaviorGraphOwner::PrefabEntity { prefab, entity } => {
                    assert_eq!((prefab.as_str(), entity.as_str()), ("relay", "mover"));
                    ("new-pad", "base")
                }
                BehaviorGraphOwner::SceneOverride {
                    scene,
                    anchor,
                    source,
                }
                | BehaviorGraphOwner::RecipeGenerated {
                    scene,
                    anchor,
                    source,
                } => {
                    assert_eq!(
                        (scene.as_str(), anchor.as_str(), source.as_str()),
                        ("linked", "patched", "nested/mover")
                    );
                    ("patch-new", "patch")
                }
            };
            (
                owner.clone(),
                BehaviorGraphBinding {
                    graph: id.clone(),
                    sensors: [("new_signal".into(), sensor.into())].into_iter().collect(),
                    variables: [
                        ("status".into(), format!("{prefix}_count")),
                        ("added".into(), format!("{prefix}_desc")),
                    ]
                    .into_iter()
                    .collect(),
                },
            )
        })
        .collect();
    assert_eq!(
        session.project().behavior_graph_prefab_sensors(
            "group",
            &[
                CharacterTriggerPhase::Entered,
                CharacterTriggerPhase::Exited
            ],
        )?,
        [
            ("nested/old-pad".into(), "old-pad".into()),
            ("nested/new-pad".into(), "new-pad".into())
        ]
    );
    assert!(
        session
            .project()
            .behavior_graph_prefab_sensors("group", &[CharacterTriggerPhase::Interacted])?
            .is_empty()
    );

    let graph = migrated_graph()?;
    let migrate = |bindings| EditCommand::MigrateBehaviorGraph {
        id: id.clone(),
        graph: Box::new(graph.clone()),
        bindings,
    };
    let resolved_machines = |session: &EditSession| {
        session
            .project()
            .scenes
            .iter()
            .filter_map(crate::Scene::entities)
            .flat_map(EntityScene::behavior_machines)
            .map(|(id, machine)| (id.to_owned(), machine.clone()))
            .collect::<Vec<_>>()
    };
    let before = session.manifest_json()?;
    let before_machines = resolved_machines(&session);
    let revision = session.revision();
    let mut missing = bindings.clone();
    missing.pop();
    let mut duplicate = bindings.clone();
    duplicate.push(bindings[0].clone());
    let mut stale = bindings.clone();
    stale[0].0 = BehaviorGraphOwner::SceneEntity {
        scene: "linked".into(),
        entity: "gone".into(),
    };
    let mut wrong_graph = bindings.clone();
    wrong_graph[0].1.graph = AssetId::parse("behavior-graph/unrelated")?;
    let mut wrong_type = bindings.clone();
    wrong_type[0]
        .1
        .variables
        .insert("status".into(), "east_enabled".into());
    let mut wrong_sensor = bindings.clone();
    wrong_sensor[2]
        .1
        .sensors
        .insert("new_signal".into(), "patched".into());
    let mut wrong_generated = bindings.clone();
    wrong_generated[3].1.variables.remove("added");
    for (candidate, issue) in [
        (missing, "missing migrated"),
        (duplicate, "unexpected or duplicate"),
        (stale, "unexpected or duplicate"),
        (wrong_graph, "must refer to"),
        (wrong_type, "east_enabled"),
        (wrong_sensor, "requires a trigger"),
        (wrong_generated, "unmapped gameplay graph variable slot"),
    ] {
        let error = session
            .execute(migrate(candidate))
            .expect_err(&format!("expected a migration rejection for {issue}"));
        assert!(format!("{error:#}").contains(issue), "{error:#}");
        assert_eq!(session.manifest_json()?, before);
        assert_eq!(session.project().behavior_graph_bindings(&id), owners);
        assert_eq!(resolved_machines(&session), before_machines);
        assert_eq!(session.revision(), revision);
        assert!(!session.can_undo());
    }

    let command = serde_json::from_slice(&serde_json::to_vec(&migrate(bindings.clone()))?)?;
    assert!(session.execute_for_scene(command, "linked")?.entities);
    let after = session.manifest_json()?;
    assert_eq!(session.undo_history().len(), 1);
    assert!(
        session
            .execute_for_scene(EditCommand::Undo {}, "direct")?
            .entities
    );
    assert_eq!(session.manifest_json()?, before);
    assert_eq!(resolved_machines(&session), before_machines);
    assert!(
        session
            .execute_for_scene(EditCommand::Redo {}, "linked")?
            .entities
    );
    assert_eq!(session.manifest_json()?, after);
    let reopened = EditSession::read_manifest(after.as_slice())?;
    for session in [session, reopened] {
        let project = session.project();
        assert_eq!(
            project
                .behavior_graph_bindings(&id)
                .into_iter()
                .collect::<Vec<_>>(),
            bindings
        );
        let linked = project.scenes[0].entities().unwrap();
        let entity = |anchor: &str, source: &str| {
            linked
                .entities
                .iter()
                .find(|row| {
                    linked
                        .prefab_member(&row.id)
                        .is_some_and(|member| member.anchor == anchor && member.source == source)
                })
                .unwrap()
        };
        let inherited_pad = entity("inherited", "nested/new-pad");
        let inherited_mover = entity("inherited", "nested/mover");
        let patched_mover = entity("patched", "nested/mover");
        let direct = &project.scenes[1].entities().unwrap().entities[0];
        for (mover, sensor, count) in [
            (inherited_mover, inherited_pad.id.as_str(), "base_count"),
            (patched_mover, "patch-new", "patch_count"),
            (direct, "east-new", "east_count"),
        ] {
            assert!(!mover.components.get(COMPONENT).unwrap().required());
            let machine = mover.components.effective_behavior_state_machine().unwrap();
            assert_eq!(machine.trigger_references().next().unwrap().0, sensor);
            assert_eq!(machine.states[1].on_enter[0].variable, count);
            assert_eq!(
                machine.states[1].on_enter[0].value,
                crate::GameplayValue::Integer(2)
            );
        }
        assert_eq!(
            linked
                .prefab_member(&patched_mover.id)
                .unwrap()
                .base
                .components
                .behavior_graph_binding()
                .unwrap()
                .variables["status"],
            "base_count"
        );
    }
    Ok(())
}
