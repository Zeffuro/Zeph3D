use anyhow::Result;
use serde_json::{Value, json};

use super::{request_all, write_fixture};

#[test]
fn particle_emitter_control_validates_edits_and_replays_saved_settings() -> Result<()> {
    let root = tempfile::tempdir()?;
    write_fixture(&root.path().join("project.json"))?;

    let settings = json!({
        "enabled":true, "seed":42, "rate":60, "lifetime_ticks":60, "max_particles":4,
        "velocity":[0.0,1.0,0.0], "velocity_jitter":0.25, "acceleration":[0.0,-0.125,0.0],
        "start_size":0.125, "end_size":0.0625, "start_color":[1.0,0.25,0.0,0.75],
        "end_color":[0.5,0.25,0.0,0.0]
    });
    let invoke = |action| json!({"kind":"invoke","action":action});
    let emitter = |entity, value: &Value| {
        json!({"kind":"invoke","action":"set_particle_emitter","edit":{
            "command":"set_particle_emitter","scene":"workshop","entity":entity,"emitter":value
        }})
    };
    let mut invalid = settings.clone();
    invalid["max_particles"] = json!(129);
    let select = |entity| json!({"kind":"select_entity","entity":entity});
    let inspect = json!({"kind":"inspect"});
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let advance = json!({"kind":"play","command":{"operation":"advance","ticks":12}});
    let frame = json!({"kind":"inspect_play_frame"});
    let replies = request_all(
        root.path(),
        &[
            json!({"kind":"actions"}),
            select("child"),
            inspect.clone(),
            emitter("child", &settings),
            inspect.clone(),
            emitter("child", &invalid),
            emitter("missing", &settings),
            inspect.clone(),
            select("root"),
            inspect.clone(),
            select("child"),
            invoke("play"),
            play("pause"),
            frame.clone(),
            advance.clone(),
            frame.clone(),
            emitter("child", &Value::Null),
            play("stop"),
            emitter("child", &Value::Null),
            inspect.clone(),
            invoke("undo"),
            inspect.clone(),
            invoke("redo"),
            inspect.clone(),
            invoke("undo"),
            invoke("save"),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(
            reply.get("error").is_some(),
            [5, 6, 16].contains(&index),
            "request {index}: {reply}"
        );
    }
    for (index, message) in [
        (5, "particle limit"),
        (6, "unknown entity"),
        (16, "Stop play"),
    ] {
        assert!(replies[index]["error"].as_str().unwrap().contains(message));
    }
    let view = |index: usize| &replies[index]["result"];
    assert!(
        view(0)
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == "set_particle_emitter" && entry["unavailable"].is_null())
    );
    assert!(view(2)["particle_emitter"].is_null());
    assert_eq!(view(4)["particle_emitter"], settings);
    assert_eq!(view(7)["particle_emitter"], settings);
    assert_eq!(view(4)["revision"], view(7)["revision"]);
    assert!(view(9)["particle_emitter"].is_null());
    assert_eq!(view(13)["tick"], 0);
    assert_eq!(view(13)["particles"], 0);
    assert_eq!(view(15)["tick"], 12);
    assert_eq!(view(15)["particles"], 4);
    assert_ne!(
        view(13)["projected_geometry_hash"],
        view(15)["projected_geometry_hash"]
    );
    assert!(view(19)["particle_emitter"].is_null());
    assert_eq!(view(21)["particle_emitter"], settings);
    assert!(view(23)["particle_emitter"].is_null());

    let reopened = request_all(
        root.path(),
        &[
            select("child"),
            inspect,
            play("start"),
            play("pause"),
            advance,
            frame,
        ],
    )?;
    for reply in &reopened {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert_eq!(reopened[1]["result"]["particle_emitter"], settings);
    assert_eq!(reopened[5]["result"], *view(15));
    Ok(())
}
