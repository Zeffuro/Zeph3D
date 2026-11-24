use super::*;

#[test]
fn character_course_play_steps_jumps_respawns_and_keeps_authored_state() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scene = "character-course";
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let advance = |ticks| json!({"kind":"play","command":{"operation":"advance","ticks":ticks}});
    let state = || json!({"kind":"inspect_play_frame"});
    let button = |device: &str, key: &str, pressed: bool| {
        json!({"kind":"game_input","event":{
            "type":"button","device":{"kind":device,"id":24},
            "control":{(device):key},"pressed":pressed
        }})
    };
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let responses = request_all(
        &path,
        &[
            json!({"kind":"select_scene","scene":scene}),
            json!({"kind":"inspect"}),
            play("start"),
            play("pause"),
            state(),
            button("keyboard", "e", true),
            button("keyboard", "e", false),
            play("step"),
            state(),
            button("gamepad", "up", true),
            button("gamepad", "jump", true),
            button("gamepad", "jump", false),
            advance(8),
            state(),
            button("gamepad", "up", false),
            menu("pause"),
            advance(15),
            state(),
            menu("back"),
            button("keyboard", "r", true),
            button("keyboard", "r", false),
            play("step"),
            state(),
            play("stop"),
            json!({"kind":"inspect"}),
            json!({"kind":"invoke","action":"reparent_entity","edit":{
                "command":"reparent_entity","scene":scene,"entity":"actor","parent":"floor"
            }}),
            json!({"kind":"inspect"}),
        ],
    )?;
    for (index, row) in responses.iter().enumerate() {
        assert_eq!(row.get("error").is_some(), index == 25, "{row}");
    }
    let result = |i: usize| &responses[i]["result"];
    let number = |value: &Value| value.as_f64().expect("number");
    let initial = &result(4)["character"];
    assert_eq!(initial["grounded"], true, "{initial}");
    assert_eq!(initial["camera_obstructed"], true, "{initial}");
    assert_eq!(result(8)["character"]["last_interaction"], "checkpoint");
    let jumped = &result(13)["character"];
    assert_eq!(jumped["grounded"], false);
    assert!(number(&jumped["feet"][1]) > number(&initial["feet"][1]) + 0.1);
    assert!(number(&jumped["feet"][2]) < number(&initial["feet"][2]));
    assert_eq!(result(17)["character"], *jumped);
    let respawned = &result(22)["character"];
    assert_eq!(respawned["respawns"], 1);
    assert_eq!(respawned["feet"], respawned["checkpoint"]);
    assert_eq!(result(24)["scene"], result(1)["scene"]);
    assert_eq!(result(24)["revision"], result(1)["revision"]);
    assert_eq!(result(26)["scene"], result(1)["scene"]);
    assert_eq!(result(26)["dirty"], false);
    assert!(
        responses[25]["error"]
            .as_str()
            .unwrap()
            .contains("must be a root")
    );
    Ok(())
}
