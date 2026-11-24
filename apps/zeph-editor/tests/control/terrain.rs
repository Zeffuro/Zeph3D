use std::fs;

use anyhow::Result;
use serde_json::{Value, json};
use zeph_render::TerrainSettings;

use super::{request_all, write_fixture};

#[test]
fn terrain_control_strokes_are_validated_undoable_and_saved() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let mut project: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    let mut other = project["scenes"][0].clone();
    other["id"] = json!("other");
    project["scenes"].as_array_mut().unwrap().push(other);
    fs::write(&manifest, serde_json::to_vec(&project)?)?;

    let invoke = |action| json!({"kind":"invoke","action":action});
    let set = |terrain: Value| {
        json!({"kind":"invoke","action":"set_terrain","edit":{
            "command":"set_terrain","scene":"workshop","terrain":terrain
        }})
    };
    let sculpt = |radius| {
        json!({"kind":"invoke","action":"sculpt_terrain","edit":{
            "command":"sculpt_terrain","scene":"workshop",
            "brush":{"center":[0,0],"radius":radius,"amount":1}
        }})
    };
    let brush = json!({"kind":"set_terrain_brush","enabled":true,"radius":0.5,"amount":1});
    let inspect = json!({"kind":"inspect"});
    let height = json!({"kind":"terrain_height","position":[0,0]});
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let mut terrain = serde_json::to_value(TerrainSettings::default())?;
    let mut invalid = terrain.clone();
    invalid["heights"] = json!([0]);
    let replies = request_all(
        root.path(),
        &[
            brush.clone(),
            set(invalid),
            set(terrain.clone()),
            height.clone(),
            brush.clone(),
            json!({"kind":"select_scene","scene":"other"}),
            inspect.clone(),
            json!({"kind":"select_scene","scene":"workshop"}),
            inspect.clone(),
            brush,
            sculpt(0.0),
            sculpt(0.5),
            height.clone(),
            invoke("undo"),
            height.clone(),
            invoke("redo"),
            height.clone(),
            play("start"),
            sculpt(0.5),
            play("stop"),
            inspect.clone(),
            invoke("save"),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(
            reply.get("error").is_some(),
            [0, 1, 10, 18].contains(&index),
            "request {index}: {reply}"
        );
    }
    let view = |index: usize| &replies[index]["result"];
    assert_eq!(view(3)["height"], 0.0);
    assert_eq!(view(4), &json!({"enabled":true,"radius":0.5,"amount":1.0}));
    assert!(view(6)["terrain"].is_null());
    assert_eq!(view(8)["terrain"], terrain);
    for index in [6, 8, 20] {
        assert_eq!(view(index)["viewport"]["terrain_brush"]["enabled"], false);
    }
    assert_eq!(view(12)["height"], 1.0);
    assert_eq!(view(14)["height"], 0.0);
    assert_eq!(view(16)["height"], 1.0);
    assert!(replies[18]["error"].as_str().unwrap().contains("Stop play"));

    let reopened = request_all(
        root.path(),
        &[
            inspect,
            height,
            json!({"kind":"terrain_height","position":[4.1,0]}),
            json!({"kind":"terrain_hit","cursor":[-1,0]}),
            json!({"kind":"terrain_hit","cursor":[480,300]}),
        ],
    )?;
    for reply in &reopened {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    terrain["heights"][8 * 17 + 8] = json!(1.0);
    assert_eq!(reopened[0]["result"]["terrain"], terrain);
    assert_eq!(reopened[1]["result"]["height"], 1.0);
    assert!(reopened[2]["result"]["height"].is_null());
    assert!(reopened[3]["result"]["hit"].is_null());
    let [x, y, z]: [f32; 3] = serde_json::from_value(reopened[4]["result"]["hit"].clone())?;
    let settings: TerrainSettings = serde_json::from_value(terrain)?;
    assert!((settings.surface_height([x, z]).unwrap() - y).abs() < 0.0001);
    Ok(())
}
