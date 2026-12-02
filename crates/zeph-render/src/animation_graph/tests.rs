use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::{
    SceneRenderer,
    action_replay::{Recorder, Recording, advance_replay_tick},
};

const GRAPH: &str = "animation-graph/signal";

fn source() -> Value {
    let graph = json!({
        "initial":"Watch",
        "states":[
            {"name":"Watch", "clip":"Idle", "looping":true},
            {"name":"Signal", "clip":"Gesture", "looping":false}
        ],
        "transitions":[
            {"from":"Watch", "to":"Signal", "blend_seconds":0.1,
             "when":{"type":"equals", "variable":"armed", "value":true}},
            {"from":"Signal", "to":"Watch", "when":{"type":"finished"}}
        ]
    });
    let arm = |id, idle, gesture, variables: Option<Value>| {
        let binding = json!({
            "type":"zeph/animation-state-machine", "version":1,
            "fields":{"graph":GRAPH, "clips":{"Idle":idle, "Gesture":gesture, "Reserve":"Extra"}}
        });
        let mut entity = json!({
            "id":id, "name":id, "visual":{"type":"skinned", "asset":"anim/gltf-signal-arm"},
            "components":[binding]
        });
        if let Some(variables) = variables {
            entity["components"][0]["fields"]["variables"] = variables;
        }
        entity
    };
    json!({
        "version":1, "title":"Shared animation", "default_scene":"main",
        "animation_graphs":{(GRAPH): graph},
        "game_variables":{"armed-b":false, "unrelated":false},
        "scenes":[{
            "id":"main", "title":"Main", "background":[0,0,0],
            "geometry":{
                "type":"entities", "gameplay_values":{"armed":false},
                "entities":[
                    arm("arm-a", "Wide Sweep", "Counter Signal", None),
                    arm("arm-b", "Counter Signal", "Wide Sweep",
                        Some(json!({"armed":"game/armed-b", "reserve":"unused"})))
                ]
            }
        }]
    })
}

fn entities(source: &mut Value) -> &mut Vec<Value> {
    source["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
}

fn manifest(source: &Value) -> Result<Project> {
    Project::read_manifest(serde_json::to_vec(source)?.as_slice())
}

fn cooked(source: &Value) -> Result<Project> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    Project::read_with_assets(&root, serde_json::to_vec(source)?.as_slice())
}

#[test]
fn shared_animation_graph_bindings_resolve_per_entity_and_round_trip() -> Result<()> {
    let mut source = source();
    entities(&mut source).extend([
        json!({"id":"inline", "name":"Inline", "visual":{"type":"skinned", "asset":"anim/gltf-signal-arm"},
            "components":[{"type":"zeph/animation-state-machine", "version":1,
                "fields":{"initial":"Idle","states":[{"name":"Idle","clip":"Wide Sweep","looping":true}]}}]}),
        json!({"id":"opaque", "name":"Opaque", "components":[
            {"type":"zeph/animation-state-machine", "version":9, "required":false,
             "fields":{"graph":"foreign/format", "later":{"data":13}}}
        ]}),
    ]);
    let project = manifest(&source)?;
    let serialized = serde_json::to_value(&project)?;
    let reopened = manifest(&serialized)?;
    assert_eq!(reopened.animation_graphs(), project.animation_graphs());
    let scene = reopened.scenes[0].entities().unwrap();
    assert!(reopened.scene_supports_replay(0));
    for (index, clips, variable) in [
        (0, ["Wide Sweep", "Counter Signal"], "armed"),
        (1, ["Counter Signal", "Wide Sweep"], "game/armed-b"),
    ] {
        let entity = &scene.entities[index];
        assert!(entity.components.has_animation_state_machine());
        assert!(entity.components.animation_state_machine().is_none());
        assert_eq!(
            entity
                .components
                .animation_graph_binding()
                .unwrap()
                .graph
                .as_str(),
            GRAPH
        );
        let machine = reopened.animation_machine(entity)?.unwrap();
        assert_eq!(machine.states[0].clip, clips[0]);
        assert_eq!(machine.states[1].clip, clips[1]);
        assert_eq!(machine.value_references().next().unwrap().0, variable);
    }
    let opaque = &scene.entities[3];
    assert!(!opaque.components.has_animation_state_machine());
    assert!(reopened.animation_machine(opaque)?.is_none());
    assert_eq!(
        serialized["scenes"][0]["geometry"]["entities"][3]["components"],
        source["scenes"][0]["geometry"]["entities"][3]["components"]
    );
    assert!(matches!(
        reopened.animation_machine(&scene.entities[2])?,
        Some(Cow::Borrowed(_))
    ));
    Ok(())
}

#[test]
fn shared_animation_graphs_reject_invalid_uses_and_overlap() -> Result<()> {
    let source = source();
    let check = |edit: fn(&mut Value), expected: &str| {
        let mut candidate = source.clone();
        edit(&mut candidate);
        let error = manifest(&candidate).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    };
    check(
        |source| {
            entities(source)[1]["components"][0]["fields"]["clips"] = json!({"Idle":"Wide Sweep"});
        },
        "unmapped animation clip slot \"Gesture\"",
    );
    check(
        |source| {
            source["game_variables"]["armed-b"] = json!("off");
        },
        "game/armed-b",
    );
    check(
        |source| {
            source["animation_graphs"][GRAPH]["transitions"][0]["also"] =
                json!([{"type":"pressed","action":{"named":"undeclared"}}]);
        },
        "undeclared action",
    );
    check(
        |source| {
            let mut entity = entities(source).remove(1);
            entity["components"][0]["fields"]["graph"] = json!("animation-graph/missing");
            source["prefabs"] = json!({"spare":{"version":1,"entities":[entity]}});
        },
        "missing animation graph asset animation-graph/missing",
    );
    check(
        |source| {
            entities(source)[0]["visual"]["markers"] =
                json!([{"clip":0,"time_ms":100,"name":"mark"}]);
        },
        "without animation markers",
    );
    check(
        |source| {
            source["scenes"][0]["geometry"]["character"] = json!({
                "actor":"arm-a", "colliders":[],
                "locomotion":{"visual":"arm-a","idle":"Wide Sweep","walk":"Counter Signal"}
            });
        },
        "locomotion visual",
    );

    let mut missing_clip = source;
    entities(&mut missing_clip)[1]["components"][0]["fields"]["clips"]["Idle"] = json!("Unknown");
    assert!(
        format!("{:#}", cooked(&missing_clip).unwrap_err()).contains("ambiguous clip \"Unknown\"")
    );
    Ok(())
}

#[test]
fn shared_animation_graph_instances_keep_independent_fixed_tick_clocks_and_blends() -> Result<()> {
    let mut source = source();
    for (index, variable, ticks) in [(0, "armed", 1), (1, "game/armed-b", 4)] {
        entities(&mut source)[index]["components"].as_array_mut().unwrap().push(json!({
            "type":"zeph/behavior-state-machine", "version":1,
            "fields":{
                "initial":"Wait", "states":[{"name":"Wait"},{"name":"Enable",
                    "on_enter":[{"variable":variable,"value":true}]}],
                "transitions":[{"from":"Wait","to":"Enable","when":{"type":"after_ticks","ticks":ticks}}]
            }
        }));
    }
    let project = cooked(&source)?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let state = |play: &SceneRenderer, id| play.animation_machine_state(id).unwrap();
    advance_replay_tick(&mut play, 0)?;
    assert_eq!(state(&play, "arm-a"), ("Signal".into(), 0.0));
    assert_eq!(state(&play, "arm-b").0, "Watch");
    for tick in 1..4 {
        advance_replay_tick(&mut play, tick)?;
    }
    assert!(state(&play, "arm-a").1 > 0.04);
    assert_eq!(state(&play, "arm-b"), ("Signal".into(), 0.0));
    let report = play.animation_machine_report()?.unwrap();
    let row = |id: &str| {
        report
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["entity"] == id)
            .unwrap()
    };
    assert!(row("arm-a")["blend"].as_f64().unwrap() > 0.4);
    assert_eq!(row("arm-b")["blend"], 0.0);
    let restart = SceneRenderer::new(&project, 0)?;
    assert_eq!(state(&restart, "arm-a"), ("Watch".into(), 0.0));
    assert_eq!(state(&restart, "arm-b"), ("Watch".into(), 0.0));
    Ok(())
}

#[test]
fn shared_animation_graph_uses_sprite_clip_names_and_preserves_sprite_blend_rules() -> Result<()> {
    let mut source = source();
    entities(&mut source)[1]["visual"] = json!({
        "type":"sprite", "texture":"texture/checker", "size":[1,1]
    });
    entities(&mut source)[1]["components"][0]["fields"]["clips"] =
        json!({"Idle":"Green", "Gesture":"Blink"});
    entities(&mut source)[1]["components"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "type":"zeph/sprite-animation", "version":1,
            "fields":{
                "initial":"Green",
                "clips":[
                    {"name":"Green", "fps":12, "frames":[[0,0,1,1]]},
                    {"name":"Blink", "fps":12, "frames":[[0,0,1,1],[1,0,1,1]]}
                ]
            }
        }));
    let error = manifest(&source).unwrap_err();
    assert!(format!("{error:#}").contains("requires zero blend durations"));
    source["animation_graphs"][GRAPH]["transitions"][0]["blend_seconds"] = json!(0.0);
    source["game_variables"]["armed-b"] = json!(true);
    let project = cooked(&source)?;
    let mut play = SceneRenderer::new(&project, 0)?;
    advance_replay_tick(&mut play, 0)?;
    assert_eq!(play.animation_machine_state("arm-a").unwrap().0, "Watch");
    assert_eq!(
        play.animation_machine_state("arm-b"),
        Some(("Signal".into(), 0.0))
    );
    entities(&mut source)[1]["components"][0]["fields"]["clips"]["Gesture"] = json!("Missing");
    let error = manifest(&source).unwrap_err();
    assert!(format!("{error:#}").contains("references missing sprite clip \"Missing\""));
    Ok(())
}

#[test]
fn shared_animation_graph_changes_invalidate_bound_replays() -> Result<()> {
    let mut source = source();
    let project = cooked(&source)?;
    let play = SceneRenderer::new(&project, 0)?;
    let encoded = Recorder::new(&project, &play, 0, 1, None)?
        .finish()
        .encode()?;
    let validate = |source: &Value| -> Result<()> {
        let project = cooked(source)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        Recording::parse(&encoded)?.run_elapsed(&project, 0, &mut play, [960.0, 540.0])?;
        Ok(())
    };
    source["game_variables"]["unrelated"] = json!(true);
    validate(&source)?;
    let mut changed_default = source.clone();
    changed_default["game_variables"]["armed-b"] = json!(true);
    source["animation_graphs"][GRAPH]["transitions"][0]["blend_seconds"] = json!(0.2);
    for candidate in [&source, &changed_default] {
        assert!(
            validate(candidate)
                .unwrap_err()
                .to_string()
                .contains("differs from the recording")
        );
    }
    Ok(())
}
