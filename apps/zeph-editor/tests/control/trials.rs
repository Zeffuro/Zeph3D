use std::collections::BTreeMap;

use super::*;

#[test]
fn traveling_pulse_moves_on_fixed_steps_and_restarts_without_pending_flights() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let frame = || json!({"kind":"inspect_play_frame"});
    let advance = |ticks| json!({"kind":"play","command":{"operation":"advance","ticks":ticks}});
    let key = |key, pressed| {
        json!({"kind":"game_input","event":{
            "type":"button","device":{"kind":"keyboard","id":18},"control":{"keyboard":key},"pressed":pressed
        }})
    };
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let requests = [
        json!({"kind":"select_scene","scene":"traveling-pulse-range"}),
        play("start"),
        play("pause"),
        frame(),
        key("f", true),
        key("f", false),
        play("step"),
        frame(),
        advance(7),
        frame(),
        menu("pause"),
        play("step"),
        frame(),
        menu("back"),
        advance(10),
        frame(),
        play("step"),
        frame(),
        advance(5),
        key("f", true),
        key("f", false),
        play("step"),
        frame(),
        key("r", true),
        key("r", false),
        play("step"),
        frame(),
        play("stop"),
        json!({"kind":"inspect"}),
    ];
    let replies = request_all(&path, &requests)?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    let trial = |index: usize| &replies[index]["result"]["character"]["trial"];
    let launched = trial(7);
    assert_eq!(launched["last_activation_tick"], 1);
    assert_eq!(launched["projectiles"][0]["launch_tick"], 1);
    assert!(launched["last_hit"].is_null());
    assert_eq!(launched["targets"][0]["health"], 55);
    assert_ne!(
        replies[3]["result"]["projected_geometry_hash"],
        replies[7]["result"]["projected_geometry_hash"]
    );
    let z = |state: &Value| state["projectiles"][0]["position"][2].as_f64().unwrap();
    assert!((z(launched) - z(trial(9)) - 1.05).abs() < 1e-5);
    assert_eq!(trial(9), trial(12));
    assert!(trial(15)["last_hit"].is_null());
    let impact = trial(17);
    assert_eq!(impact["last_impact_tick"], 19);
    assert_eq!(impact["last_hit"], "near-target");
    assert_eq!(impact["targets"][0]["health"], 0);
    assert_eq!(impact["targets"][2]["health"], 80);
    assert!(impact["projectiles"].is_null());
    assert_eq!(trial(22)["projectiles"][0]["launch_tick"], 25);
    let reset = trial(26);
    assert_eq!(reset["restarts"], 1);
    assert_eq!(reset["targets"][0]["health"], 55);
    assert!(reset["projectiles"].is_null());
    assert!(reset["last_impact_tick"].is_null());
    assert_eq!(replies[28]["result"]["revision"], 0);
    assert_eq!(replies[28]["result"]["dirty"], false);
    Ok(())
}

#[test]
fn range_applies_ability_cooldowns_masks_pause_and_round_restart() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scene = "arcade-range";
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let frame = || json!({"kind":"inspect_play_frame"});
    let input = |device: &str, key: &str, pressed: bool| {
        json!({"kind":"game_input","event":{
            "type":"button","device":{"kind":device,"id":18},"control":{(device):key},"pressed":pressed
        }})
    };
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let commands = [
        ("scene", json!({"kind":"select_scene","scene":scene})),
        ("before", json!({"kind":"inspect"})),
        ("start", play("start")),
        ("pause", play("pause")),
        ("initial", frame()),
        ("first_down", input("keyboard", "f", true)),
        ("first_up", input("keyboard", "f", false)),
        ("first_step", play("step")),
        ("first", frame()),
        ("early_down", input("gamepad", "ability", true)),
        ("early_up", input("gamepad", "ability", false)),
        ("early_step", play("step")),
        ("early", frame()),
        ("menu", menu("pause")),
        ("frozen_step", play("step")),
        ("frozen", frame()),
        ("back", menu("back")),
        (
            "advance",
            json!({"kind":"play","command":{"operation":"advance","ticks":22}}),
        ),
        ("last_down", input("gamepad", "ability", true)),
        ("last_up", input("gamepad", "ability", false)),
        ("last_step", play("step")),
        ("won", frame()),
        ("reset_down", input("keyboard", "r", true)),
        ("reset_up", input("keyboard", "r", false)),
        ("reset_step", play("step")),
        ("reset", frame()),
        ("stop", play("stop")),
        (
            "remove_status",
            json!({"kind":"invoke","action":"edit_runtime_ui","edit":{
                "command":"edit_runtime_ui","document":"ui/ability-trials",
                "operation":{"operation":"delete_widget","widget":4}
            }}),
        ),
        ("after", json!({"kind":"inspect"})),
    ];
    let requests: Vec<_> = commands
        .iter()
        .map(|(_, request)| request.clone())
        .collect();
    let replies = request_all(&path, &requests)?;
    let mut results = BTreeMap::new();
    for ((name, _), reply) in commands.into_iter().zip(&replies) {
        if name == "remove_status" {
            assert!(
                reply["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("trial HUD label 4")),
                "{reply}"
            );
        } else {
            assert!(reply.get("error").is_none(), "{name} {reply}");
            results.insert(name, &reply["result"]);
        }
    }

    let trial = |name| &results[name]["character"]["trial"];
    assert_eq!(trial("initial")["hostile_remaining"], 2);
    assert_eq!(trial("first")["last_hit"], "near-target");
    assert_eq!(trial("first")["cooldown_remaining"], 24);
    assert_eq!(trial("first")["targets"][2]["health"], 80);
    assert!(results["first"]["vertices"].as_u64() < results["initial"]["vertices"].as_u64());
    assert_eq!(trial("early")["activations"], 1);
    assert_eq!(trial("frozen"), trial("early"));
    assert_eq!(trial("won")["last_activation_tick"], 25);
    assert_eq!(trial("won")["last_hit"], "far-target");
    assert_eq!(trial("won")["won"], true);
    assert_eq!(trial("reset")["restarts"], 1);
    assert_eq!(trial("reset")["hostile_remaining"], 2);
    assert_eq!(trial("reset")["cooldown_remaining"], 0);
    assert_eq!(
        results["reset"]["projected_geometry_hash"],
        results["initial"]["projected_geometry_hash"]
    );
    assert_eq!(results["before"]["scene"], results["after"]["scene"]);
    assert_eq!(results["after"]["revision"], 0);
    assert_eq!(results["after"]["dirty"], false);
    Ok(())
}
