use std::{path::Path, time::Duration};

use anyhow::Result;
use serde_json::{Value, json};
use zeph_input::{Action, ActionMap, ActionName, PlayerActions};

use crate::{
    Project, SceneRenderer,
    editing::{EditCommand, EditSession, EntityPropertyEdit},
};

fn source() -> Result<Vec<u8>> {
    let machine = |action| {
        json!({
            "type": "zeph/animation-state-machine", "version": 1, "fields": {
                "initial": "Standby", "states": [
                    {"name": "Standby", "clip": "Wide Sweep", "looping": true},
                    {"name": "Transmit", "clip": "Counter Signal", "looping": false},
                ], "transitions": [
                    {"from": "Standby", "to": "Transmit", "when": {"type": "pressed", "action": {"named": action}}, "blend_seconds": 0.05},
                    {"from": "Transmit", "to": "Standby", "when": {"type": "finished"}}
                ]
            }
        })
    };
    let manifest = json!({
        "version": 1, "title": "Animation machines", "default_scene": "props",
        "input_bindings": {"bindings": [], "named_actions": ["transmit-a", "transmit-b"]},
        "scenes": [{"id":"props", "title":"Props", "background":[0,0,0], "geometry":{
            "type":"entities", "entities": [
                {"id":"arm-a", "name":"Arm A", "visual":{"type":"skinned", "asset":"anim/gltf-signal-arm"}, "components":[machine("transmit-a")]},
                {"id":"arm-b", "name":"Arm B", "visual":{"type":"skinned", "asset":"anim/gltf-signal-arm"}, "components":[machine("transmit-b")]},
            ]
        }}]
    });
    Ok(serde_json::to_vec(&manifest)?)
}

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
}

fn press(name: &str) -> Result<PlayerActions> {
    let action = Action::Named(ActionName::new(name)?);
    Ok(serde_json::from_value(
        json!({"held":[], "pressed":[action], "released":[]}),
    )?)
}

fn time(tick: u64) -> Duration {
    Duration::from_nanos((tick * 1_000_000_000).div_ceil(60))
}

#[test]
fn animator_only_scene_routes_actions_and_keeps_independent_fixed_clocks() -> Result<()> {
    let project = Project::read_with_assets(&root(), source()?.as_slice())?;
    let skin = project
        .animation_asset(&zeph_asset::AssetId::parse("anim/gltf-signal-arm")?)
        .unwrap();
    let finish = (skin.clips()[1].duration * 60.0).ceil() as u64 + 20;
    assert!(project.scene_supports_replay(0));
    let mut play = SceneRenderer::new(&project, 0)?;
    assert!(play.requires_input_tick_simulation());
    play.apply_input(&press("transmit-a")?)?;
    play.advance_simulation(time(1))?;
    let state = |play: &SceneRenderer, entity| play.animation_machine_state(entity).unwrap();
    assert_eq!(state(&play, "arm-a"), ("Transmit".into(), 0.0));
    assert_eq!(state(&play, "arm-b").0, "Standby");
    play.advance_simulation(time(4))?;
    let (phase, seconds) = state(&play, "arm-a");
    assert_eq!(phase, "Transmit");
    assert!(seconds > 0.04);
    play.apply_input(&press("transmit-b")?)?;
    play.advance_simulation(time(5))?;
    assert!(state(&play, "arm-a").1 > seconds);
    assert_eq!(state(&play, "arm-b"), ("Transmit".into(), 0.0));
    for tick in 6..=finish {
        play.advance_simulation(time(tick))?;
    }
    assert_eq!(state(&play, "arm-a").0, "Standby");
    assert_eq!(state(&play, "arm-b").0, "Standby");
    Ok(())
}

#[test]
fn animator_dependencies_reject_invalid_edits_without_changing_history() -> Result<()> {
    let mut session = EditSession::read_manifest(br#"{"version":1,"title":"Empty","default_scene":"main","scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{"type":"entities","entities":[]}}]}"#.as_slice())?;
    let mut manifest: Value = serde_json::from_slice(&source()?)?;
    let geometry = &mut manifest["scenes"][0]["geometry"];
    geometry["gameplay_values"] = json!({"armed": false});
    geometry["entities"][1]["components"][0]["fields"]["transitions"][0]["when"] =
        json!({"type": "equals", "variable": "armed", "value": true});
    session.restore_manifest(&root(), serde_json::to_vec(&manifest)?.as_slice())?;
    let original = session.inspect_scene("props")?;
    let original = serde_json::to_value(original)?;
    assert!(
        session
            .execute(EditCommand::SetInputMap {
                map: ActionMap::default()
            })
            .is_err()
    );
    assert!(
        session
            .execute(EditCommand::SetGameplayValue {
                scene: "props".into(),
                name: "armed".into(),
                value: None,
            })
            .unwrap_err()
            .to_string()
            .contains("animation state machine")
    );
    let mut fields = original["geometry"]["entities"][0]["components"][0]["fields"].clone();
    fields["states"][0]["clip"] = Value::String("Does not exist".into());
    let value = Some(Box::new(serde_json::from_value(fields)?));
    assert!(
        session
            .execute(EditCommand::SetEntityProperty {
                scene: "props".into(),
                entities: vec!["arm-a".into()],
                property: EntityPropertyEdit::AnimationStateMachine { value },
            })
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(session.inspect_scene("props")?)?,
        original
    );
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn animator_replay_rejects_a_changed_referenced_game_default() -> Result<()> {
    let mut manifest: Value = serde_json::from_slice(&source()?)?;
    manifest["game_variables"] = json!({"armed": false, "unrelated": false});
    manifest["scenes"][0]["geometry"]["entities"][0]["components"][0]["fields"]["transitions"][0]
        ["also"] = json!([{"type": "equals", "variable": "game/armed", "value": true}]);
    let load = |manifest: &Value| {
        Project::read_with_assets(&root(), serde_json::to_vec(manifest)?.as_slice())
    };
    let original = load(&manifest)?;
    let play = SceneRenderer::new(&original, 0)?;
    let recording = crate::action_replay::Recorder::new(&original, &play, 0, 1, None)?
        .finish()
        .encode()?;
    let check = |manifest: &Value| -> Result<()> {
        let project = load(manifest)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        crate::action_replay::Recording::parse(&recording)?.run_elapsed(
            &project,
            0,
            &mut play,
            [960.0, 540.0],
        )?;
        Ok(())
    };
    manifest["game_variables"]["unrelated"] = json!(true);
    check(&manifest)?;
    manifest["game_variables"]["armed"] = json!(true);
    assert!(
        check(&manifest)
            .unwrap_err()
            .to_string()
            .contains("differs from the recording")
    );
    Ok(())
}

#[test]
fn animator_samples_resolved_controller_movement_on_the_same_tick() -> Result<()> {
    let mut manifest: Value = serde_json::from_slice(&source()?)?;
    let geometry = &mut manifest["scenes"][0]["geometry"];
    let horizontal = |comparison| {
        json!({"type": "controller_speed", "speed": "horizontal",
        "comparison": comparison, "meters_per_second": 0.2})
    };
    let grounded = |grounded| json!({"type": "controller_grounded", "grounded": grounded});
    let machine = json!({
        "type": "zeph/animation-state-machine", "version": 1, "fields": {
            "initial": "Rest", "states": [
                {"name": "Rest", "clip": "Wide Sweep", "looping": true},
                {"name": "Move", "clip": "Counter Signal", "looping": true},
                {"name": "Descend", "clip": "Wide Sweep", "looping": true}
            ], "transitions": [
                {"from": "Rest", "to": "Move", "when": grounded(true), "also": [horizontal("above")]},
                {"from": "Move", "to": "Rest", "when": grounded(true), "also": [horizontal("at_or_below")]},
                {"from": "Move", "to": "Descend", "when": grounded(false), "also": [
                    {"type": "controller_speed", "speed": "vertical", "comparison": "at_or_below", "meters_per_second": -0.2}
                ]},
                {"from": "Descend", "to": "Rest", "when": grounded(true)}
            ]
        }
    });
    geometry["entities"][0]["parent"] = json!("rig");
    for i in 0..2 {
        geometry["entities"][i]["components"] = json!([machine]);
    }
    geometry["entities"].as_array_mut().unwrap().extend([
        json!({"id": "actor", "name": "Actor"}),
        json!({"id": "rig", "name": "Rig", "parent": "actor"}),
        json!({"id": "ledge", "name": "Ledge", "transform": {"translation": [0, -0.2, 0], "scale": [1.2, 0.2, 2]}}),
        json!({"id": "landing", "name": "Landing", "transform": {"translation": [4, -1.5, 0], "scale": [4, 0.2, 2]}}),
    ]);
    geometry["character"] = json!({
        "actor": "actor", "movement_basis": "world", "motor": {"jump_enabled": false},
        "colliders": [{"entity": "ledge"}, {"entity": "landing"}]
    });
    let project = Project::read_with_assets(&root(), serde_json::to_vec(&manifest)?.as_slice())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let step =
        |scene: &mut SceneRenderer, tick, held: &[Action], pressed: &[Action]| -> Result<()> {
            scene.apply_input(&serde_json::from_value(
                json!({"held": held, "pressed": pressed, "released": []}),
            )?)?;
            scene.advance_simulation(time(tick))
        };
    let state = |scene: &SceneRenderer, entity| scene.animation_machine_state(entity).unwrap().0;
    step(&mut scene, 1, &[], &[Action::Jump])?;
    assert!(scene.character_snapshot().unwrap().grounded);
    assert_eq!(state(&scene, "arm-a"), "Rest");
    step(&mut scene, 2, &[Action::MoveRight], &[])?;
    assert_eq!(state(&scene, "arm-a"), "Move");
    assert_eq!(state(&scene, "arm-b"), "Rest");
    step(&mut scene, 3, &[], &[])?;
    assert_eq!(state(&scene, "arm-a"), "Rest");

    let mut descended = false;
    for tick in 4..=110 {
        let held = if descended {
            &[][..]
        } else {
            &[Action::MoveRight][..]
        };
        step(&mut scene, tick, held, &[])?;
        let actor = scene.character_snapshot().unwrap();
        let current = state(&scene, "arm-a");
        if current == "Descend" {
            assert!(!actor.grounded);
            descended = true;
        }
        if descended && actor.grounded {
            assert_eq!(actor.ground, Some("landing"));
            assert_eq!(current, "Rest");
            assert_eq!(state(&scene, "arm-b"), "Rest");
            return Ok(());
        }
    }
    anyhow::bail!("the controller did not both descend and land")
}
