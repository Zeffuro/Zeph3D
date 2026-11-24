use std::collections::BTreeMap;

use super::*;

#[test]
fn lane_hero_input_combat_layers_and_restart_are_isolated_from_authoring() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let advance = |ticks| json!({"kind":"play","command":{"operation":"advance","ticks":ticks}});
    let inspect = || json!({"kind":"inspect_play_frame"});
    let order = |command| json!({"kind":"navigation_order","command":command});
    let move_to = || order(json!({"type":"move","destination":{"x":10,"z":5}}));
    let button = |key, pressed| {
        json!({"kind":"game_input","event":{
            "type":"button","device":{"kind":"keyboard","id":18},"control":{"keyboard":key},"pressed":pressed
        }})
    };
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let commands = [
        (
            "scene",
            json!({"kind":"select_scene","scene":"lane-battle"}),
        ),
        ("before", json!({"kind":"inspect"})),
        ("start", play("start")),
        ("pause", play("pause")),
        ("initial", inspect()),
        (
            "select_enemy",
            order(json!({"type":"select","units":["enemy-one"]})),
        ),
        (
            "retire_enemy",
            order(json!({"type":"set_unit_enabled","unit":"enemy-one","enabled":false})),
        ),
        ("first_wave", play("step")),
        ("spawned", inspect()),
        ("ability_down", button("f", true)),
        ("ability_up", button("f", false)),
        ("cast", play("step")),
        ("cast_outside_vision", inspect()),
        ("menu", menu("pause")),
        ("masked_order", move_to()),
        ("frozen_step", play("step")),
        ("frozen", inspect()),
        ("back", menu("back")),
        ("move", move_to()),
        ("traverse", advance(120)),
        ("in_vision", inspect()),
        ("reset_down", button("r", true)),
        ("reset_up", button("r", false)),
        ("reset", play("step")),
        ("restarted", inspect()),
        ("stop", play("stop")),
        ("after", json!({"kind":"inspect"})),
    ];
    let requests: Vec<_> = commands
        .iter()
        .map(|(_, request)| request.clone())
        .collect();
    let replies = request_all(&path, &requests)?;
    let mut results = BTreeMap::new();
    for ((name, _), reply) in commands.into_iter().zip(&replies) {
        let expected = match name {
            "select_enemy" => Some("uncontrolled"),
            "retire_enemy" => Some("Combat controls lane unit lifetimes"),
            "masked_order" => Some("owns input"),
            _ => None,
        };
        if let Some(reason) = expected {
            assert!(
                reply["error"]
                    .as_str()
                    .is_some_and(|error| error.contains(reason)),
                "{reply}"
            );
        } else {
            assert!(reply.get("error").is_none(), "{name} {reply}");
            results.insert(name, &reply["result"]);
        }
    }

    let board = |name| &results[name]["navigation"];
    let lane = |name| &board(name)["lane"];
    assert_eq!(board("initial")["selected"], 1);
    assert_eq!(lane("initial")["phase"], "running");
    assert_eq!(lane("initial")["actors"][1]["visible"], false);
    assert_eq!(lane("spawned")["waves"], 1);
    assert_eq!(board("spawned")["queued_orders"], 4);
    assert_eq!(lane("spawned")["actors"][4]["alive"], true);
    assert_eq!(lane("spawned")["actors"][4]["visible"], false);
    let early = lane("cast_outside_vision");
    assert_eq!(early["casts"], 1);
    assert_eq!(early["hits"], 0);
    assert_eq!(early["energy"], 46);
    assert_eq!(early["cooldown_remaining"], 30);
    assert_eq!(lane("frozen"), early);
    assert_eq!(lane("in_vision")["actors"][1]["visible"], true);
    assert_eq!(
        board("in_vision")["units"][0]["cell"],
        json!({"x":10,"z":5})
    );
    assert_eq!(lane("restarted"), lane("initial"));
    assert_eq!(board("restarted")["queued_orders"], 0);
    assert_eq!(
        board("restarted")["units"][0]["position"],
        board("initial")["units"][0]["position"]
    );
    assert_eq!(results["before"]["scene"], results["after"]["scene"]);
    assert_eq!(results["after"]["dirty"], false);
    Ok(())
}
