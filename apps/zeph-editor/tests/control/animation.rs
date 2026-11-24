use std::fs;

use anyhow::Result;
use serde_json::json;

use super::{request_all, write_fixture};

pub(super) fn write_animation_fixture(root: &std::path::Path) -> Result<()> {
    write_fixture(&root.join("project.json"))?;
    let assets = root.join("assets/anim");
    fs::create_dir_all(&assets)?;
    fs::write(
        assets.join("signal-arm.zasset"),
        include_bytes!("../../../../projects/showcase/assets/anim/signal-arm.zasset"),
    )?;
    Ok(())
}

#[test]
fn skinned_scene_control_validates_edits_and_plays_saved_clips() -> Result<()> {
    let root = tempfile::tempdir()?;
    write_animation_fixture(root.path())?;
    let create = |asset| {
        json!({"kind":"invoke","action":"create_skinned_scene","edit":{
            "command":"create_skinned_scene","id":"animated","title":"Animated","asset":asset,
            "playback":{"clip":0,"blend_to":null,"blend_weight":0.0,"speed":1.0,"looping":true}
        }})
    };
    let set = |clip, speed| {
        json!({"kind":"invoke","action":"set_animation_playback","edit":{
            "command":"set_animation_playback","scene":"animated",
            "playback":{"clip":clip,"blend_to":0,"blend_weight":0.25,"speed":speed,"looping":false}
        }})
    };
    let inspect = || json!({"kind":"inspect"});
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let frame = || json!({"kind":"inspect_play_frame"});
    let replies = request_all(
        root.path(),
        &[
            json!({"kind":"actions"}),
            create("anim/missing"),
            inspect(),
            create("anim/signal-arm"),
            inspect(),
            set(1000, 1.0),
            set(1, 9.0),
            inspect(),
            set(1, 1.25),
            inspect(),
            json!({"kind":"invoke","action":"undo"}),
            inspect(),
            json!({"kind":"invoke","action":"redo"}),
            inspect(),
            play("start"),
            play("pause"),
            frame(),
            json!({"kind":"play","command":{"operation":"advance","ticks":24}}),
            frame(),
            set(0, 1.0),
            play("stop"),
            json!({"kind":"invoke","action":"save"}),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(
            reply.get("error").is_some(),
            [1, 5, 6, 19].contains(&index),
            "request {index}: {reply}"
        );
    }
    let actions = replies[0]["result"].as_array().unwrap();
    for id in ["create_skinned_scene", "set_animation_playback"] {
        assert!(actions.iter().any(|entry| entry["id"] == id));
    }
    let view = |index: usize| &replies[index]["result"];
    assert_eq!(view(2)["revision"], 0);
    assert_eq!(view(2)["scene"]["id"], "workshop");
    assert!(view(2)["animation"].is_null());
    assert_eq!(view(4)["scene"]["id"], "animated");
    assert_eq!(view(4)["scene_tabs"], json!(["workshop", "animated"]));
    assert_eq!(view(4)["animation"]["asset"], "anim/signal-arm");
    assert_eq!(view(4)["animation"]["clips"][1]["name"], "Clip 2");
    assert_eq!(view(4)["revision"], view(7)["revision"]);
    assert_eq!(view(4)["animation"], view(7)["animation"]);
    assert_eq!(view(4)["animation"], view(11)["animation"]);
    assert_eq!(view(9)["animation"], view(13)["animation"]);
    assert_eq!(
        view(13)["animation"]["playback"],
        json!({"clip":1,"blend_to":0,"blend_weight":0.25,"speed":1.25,"looping":false})
    );
    assert_eq!(view(16)["tick"], 0);
    assert_eq!(view(18)["tick"], 24);
    assert_ne!(
        view(16)["projected_geometry_hash"],
        view(18)["projected_geometry_hash"]
    );
    let reopened = request_all(
        root.path(),
        &[json!({"kind":"select_scene","scene":"animated"}), inspect()],
    )?;
    assert_eq!(reopened[1]["result"]["animation"], view(13)["animation"]);
    Ok(())
}
