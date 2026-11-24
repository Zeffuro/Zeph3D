use std::collections::BTreeMap;

use super::*;

#[test]
fn local_duel_routes_two_players_and_resolves_a_fixed_trade() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let advance = |ticks| json!({"kind":"play","command":{"operation":"advance","ticks":ticks}});
    let frame = || json!({"kind":"inspect_play_frame"});
    let key = |id, key, pressed| {
        json!({"kind":"game_input","event":{
            "type":"button","device":{"kind":"keyboard","id":id},
            "control":{"keyboard":key},"pressed":pressed
        }})
    };
    let commands = [
        ("scene", json!({"kind":"select_scene","scene":"duel-lab"})),
        ("initial_document", json!({"kind":"inspect"})),
        ("start", play("start")),
        ("pause", play("pause")),
        ("p1_move", key(0, "d", true)),
        ("p2_move", key(1, "j", true)),
        ("approach", advance(28)),
        ("p1_stop", key(0, "d", false)),
        ("p2_stop", key(1, "j", false)),
        ("before_attack", frame()),
        ("p1_attack", key(0, "f", true)),
        ("p1_release", key(0, "f", false)),
        ("p2_attack", key(1, "k", true)),
        ("p2_release", key(1, "k", false)),
        ("startup", advance(6)),
        ("last_startup", frame()),
        ("contact", play("step")),
        ("traded", frame()),
        ("freeze", advance(5)),
        ("after_freeze", frame()),
        ("reset_down", key(0, "r", true)),
        ("reset_up", key(0, "r", false)),
        ("reset", play("step")),
        ("restarted", frame()),
        ("stop", play("stop")),
        ("current_document", json!({"kind":"inspect"})),
    ];
    let requests: Vec<_> = commands
        .iter()
        .map(|(_, request)| request.clone())
        .collect();
    let replies = request_all(&path, &requests)?;
    let mut results = BTreeMap::new();
    for ((name, _), reply) in commands.into_iter().zip(&replies) {
        assert!(reply.get("error").is_none(), "{name} {reply}");
        results.insert(name, &reply["result"]);
    }

    let report = |name| &results[name]["duel"];
    let state = |name| &report(name)["state"];
    assert_eq!(state("before_attack")["fighters"][0]["x"], -284);
    assert_eq!(state("before_attack")["fighters"][1]["x"], 284);
    assert_eq!(state("last_startup")["fighters"][0]["attack"]["frame"], 5);
    assert_eq!(state("last_startup")["fighters"][1]["health"], 100);
    assert!(report("last_startup")["boxes"][0]["hit"].is_null());
    assert_eq!(state("traded")["fighters"][0]["health"], 75);
    assert_eq!(state("traded")["fighters"][1]["health"], 75);
    assert_eq!(state("traded")["hitstop"], 5);
    assert!(report("traded")["boxes"][0]["hit"].is_object());
    assert_eq!(
        state("after_freeze")["round_tick"],
        state("traded")["round_tick"]
    );
    assert_eq!(state("after_freeze")["hitstop"], 0);
    assert_eq!(state("restarted")["round_tick"], 0);
    assert_eq!(state("restarted")["fighters"][0]["health"], 100);
    assert_eq!(state("restarted")["fighters"][1]["x"], 2300);
    let history = state("restarted")["history"].as_array().unwrap();
    assert_eq!(history.last().unwrap()["reset"], true);
    assert_eq!(
        results["initial_document"]["scene"],
        results["current_document"]["scene"]
    );
    assert_eq!(results["current_document"]["dirty"], false);
    Ok(())
}
