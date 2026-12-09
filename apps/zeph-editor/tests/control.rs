use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

#[path = "control/animation.rs"]
mod animation;
#[path = "control/asset_assignment.rs"]
mod asset_assignment;
#[path = "control/camera.rs"]
mod camera;
#[path = "control/character.rs"]
mod character;
#[path = "control/clipboard.rs"]
mod clipboard;
#[path = "control/duel.rs"]
mod duel;
#[path = "control/duplicate.rs"]
mod duplicate;
#[cfg(feature = "wasm")]
#[path = "control/extension_packages.rs"]
mod extension_packages;
#[path = "control/extensions.rs"]
mod extensions;
#[path = "control/hdr.rs"]
mod hdr;
#[path = "control/lane.rs"]
mod lane;
#[path = "control/large_scene.rs"]
mod large_scene;
#[path = "control/navigation.rs"]
mod navigation;
#[path = "control/nvidia.rs"]
mod nvidia;
#[path = "control/ordinary_properties.rs"]
mod ordinary_properties;
#[path = "control/particles.rs"]
mod particles;
#[path = "control/physics_hinges.rs"]
mod physics_hinges;
#[path = "control/properties.rs"]
mod properties;
#[path = "control/recent_projects.rs"]
mod recent_projects;
#[path = "control/recipes.rs"]
mod recipes;
#[path = "control/recovery.rs"]
mod recovery;
#[path = "control/runtime_ui.rs"]
mod runtime_ui;
#[path = "control/terrain.rs"]
mod terrain;
#[path = "control/trials.rs"]
mod trials;

fn write_fixture(manifest: &std::path::Path) -> Result<()> {
    fs::write(
        manifest,
        serde_json::to_vec(&json!({
            "version": 1,
            "title": "Project",
            "default_scene": "workshop",
            "scenes": [{
                "id": "workshop",
                "title": "Workshop",
                "background": [0.0, 0.0, 0.0],
                "geometry": {
                    "type": "entities",
                    "entities": [
                        {"id": "root", "name": "Assembly"},
                        {"id": "child", "name": "Cube", "parent": "root", "visual": {"type": "cube"}}
                    ]
                }
            }]
        }))?,
    )?;
    Ok(())
}

fn request_all(path: &std::path::Path, requests: &[Value]) -> Result<Vec<Value>> {
    request_all_with_state(path, None, requests)
}

fn request_all_with_state(
    path: &std::path::Path,
    state: Option<&std::path::Path>,
    requests: &[Value],
) -> Result<Vec<Value>> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeph-editor"));
    if let Some(state) = state {
        command.arg("--state-dir").arg(state);
    }
    let mut child = command
        .arg("--control-stdio")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    {
        let mut input = child.stdin.take().context("control input not connected")?;
        for (id, command) in requests.iter().enumerate() {
            writeln!(input, "{}", json!({"version":1,"id":id,"command": command}))?;
        }
    }
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replies: Vec<Value> = std::str::from_utf8(&output.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert_eq!(replies.len(), requests.len());
    for (id, reply) in replies.iter().enumerate() {
        assert_eq!(reply["id"], id);
    }
    Ok(replies)
}

#[test]
fn game_input_uses_fixed_ticks_and_persists_authored_bindings() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version": 1, "title": "Project", "default_scene": "input",
            "scenes": [{
                "id": "input", "title": "Input", "background": [0.0, 0.0, 0.0],
                "geometry": {"type": "input_workshop"}
            }]
        }))?,
    )?;

    let input = |event| json!({"kind":"game_input","event":event});
    let button = |pressed| {
        input(json!({
            "type":"button","device":{"kind":"keyboard","id":200},
            "control":{"keyboard":"d"},"pressed":pressed
        }))
    };
    let context = |name| input(json!({"type":"set_context","context":name}));
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let frame = json!({"kind":"inspect_play_frame"});
    let inspect = json!({"kind":"inspect_game_input"});
    let results = request_all(
        root.path(),
        &[
            play("start"),
            play("pause"),
            button(true),
            button(false),
            frame.clone(),
            play("step"),
            frame.clone(),
            play("step"),
            frame.clone(),
            context("menu"),
            button(true),
            play("step"),
            frame.clone(),
            context("gameplay"),
            play("step"),
            frame.clone(),
            button(false),
            button(true),
            play("step"),
            frame,
            inspect.clone(),
            play("stop"),
        ],
    )?;
    for reply in &results {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    for (index, expected) in [
        (4, 0.0),
        (6, 0.045),
        (8, 0.045),
        (12, 0.045),
        (15, 0.045),
        (19, 0.09),
    ] {
        let value = results[index]["result"]["input_position"][0]
            .as_f64()
            .unwrap();
        assert!((value - expected).abs() < 1e-6, "frame {index}: {value}");
    }

    let default = results[20]["result"]["map"].clone();
    let mut custom = default.clone();
    let binding = custom["bindings"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["context"] == "gameplay" && row["control"]["keyboard"] == "d")
        .unwrap();
    binding["control"]["keyboard"] = json!("q");
    let set = json!({"kind":"invoke","action":"set_input_map","edit":{"command":"set_input_map","map":custom}});
    let undo = json!({"kind":"invoke","action":"undo"});
    let save = json!({"kind":"invoke","action":"save"});
    let results = request_all(
        root.path(),
        &[
            set.clone(),
            inspect.clone(),
            undo,
            inspect.clone(),
            set,
            save,
        ],
    )?;
    for reply in &results {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert_eq!(results[1]["result"]["map"], custom);
    assert_eq!(results[3]["result"]["map"], default);
    assert_eq!(
        request_all(root.path(), &[inspect])?[0]["result"]["map"],
        custom
    );
    Ok(())
}

#[test]
fn live_play_recording_keeps_tap_edges_and_rejects_replacing_a_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let path = root.path().join("actions.json");
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Recording","default_scene":"input",
            "scenes":[{"id":"input","title":"Input","background":[0,0,0],
                "geometry":{"type":"input_workshop"}}]
        }))?,
    )?;
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let button = |pressed| {
        json!({"kind":"game_input","event":{
            "type":"button","device":{"kind":"keyboard","id":0},
            "control":{"keyboard":"d"},"pressed":pressed
        }})
    };
    let save = json!({"kind":"save_play_recording","path":path});
    let results = request_all(
        root.path(),
        &[
            play("start_recording"),
            play("pause"),
            button(true),
            button(false),
            play("step"),
            play("step"),
            play("stop"),
            save.clone(),
            save,
        ],
    )?;
    assert!(
        results[..8]
            .iter()
            .all(|reply| reply.get("error").is_none()),
        "{results:?}"
    );
    assert!(results[8].get("error").is_some());
    assert_eq!(results[0]["result"]["recording"], true);
    assert_eq!(results[6]["result"]["last_recording"]["ticks"], 2);
    let bytes = fs::read(&path)?;
    let wire: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(wire["action_schema_version"], 2);
    assert_eq!(wire["frames"].as_array().unwrap().len(), 1);
    assert_eq!(
        wire["frames"][0]["input"]["players"][0]["pressed"],
        json!(["move_right"])
    );
    assert_eq!(
        wire["frames"][0]["input"]["players"][0]["released"],
        json!(["move_right"])
    );
    let project = zeph_render::Project::load(root.path())?;
    let mut scene = zeph_render::SceneRenderer::new(&project, 0)?;
    zeph_render::action_replay::Recording::parse(&bytes)?.run(
        &project,
        0,
        &mut scene,
        [960.0, 600.0],
    )?;
    assert!((scene.input_position().unwrap()[0] - 0.045).abs() < 1e-6);
    Ok(())
}

#[test]
fn export_control_rejects_an_active_preview_and_exposes_the_dock() -> Result<()> {
    let root = tempfile::tempdir()?;
    write_fixture(&root.path().join("project.json"))?;
    let replies = request_all(
        root.path(),
        &[
            json!({"kind":"activate_panel","panel":"export"}),
            json!({"kind":"inspect"}),
            json!({"kind":"begin_edit"}),
            json!({"kind":"start_export","request":{
                "player":"zeph-player",
                "mode":{"kind":"export","output":"standalone"}
            }}),
            json!({"kind":"cancel_export"}),
            json!({"kind":"cancel_edit"}),
            json!({"kind":"inspect_export"}),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply.get("error").is_some(), index == 3, "{reply}");
    }
    let panels = replies[1]["result"]["panels"].as_array().unwrap();
    assert!(
        panels
            .iter()
            .any(|panel| panel["panel"] == "export" && panel["active"] == true)
    );
    assert!(
        replies[3]["error"]
            .as_str()
            .unwrap()
            .contains("current edit")
    );
    assert_eq!(replies[4]["result"]["cancelled"], false);
    assert!(replies[6]["result"]["job"].is_null());
    assert!(replies[6]["result"]["package"].is_null());
    assert!(!root.path().join("standalone").exists());
    Ok(())
}

#[test]
fn profiler_remains_windowless_and_collider_view_does_not_edit_the_project() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let mut project: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    project["scenes"].as_array_mut().unwrap().push(json!({
        "id":"physics", "title":"Physics", "background":[0,0,0],
        "geometry":{
            "type":"physics_2d", "gravity":[0,-9.81],
            "bodies":[{
                "kind":"static", "position":[0,0], "color":[0.4,0.5,0.7],
                "collider":{"type":"box","half_extents":[1,1]},
            }],
        },
    }));
    let original = serde_json::to_vec(&project)?;
    fs::write(&manifest, &original)?;
    let inspect = json!({"kind":"inspect_profiler"});
    let collider = |enabled| json!({"kind":"set_collider_view","enabled":enabled});
    let frame = json!({"kind":"inspect_play_frame"});
    let replies = request_all(
        root.path(),
        &[
            json!({"kind":"activate_panel","panel":"profiler"}),
            json!({"kind":"set_profiler_capture","enabled":true}),
            collider(true),
            inspect.clone(),
            json!({"kind":"select_scene","scene":"physics"}),
            json!({"kind":"play","command":{"operation":"start"}}),
            json!({"kind":"play","command":{"operation":"pause"}}),
            frame.clone(),
            collider(true),
            frame.clone(),
            inspect.clone(),
            collider(false),
            frame,
            json!({"kind":"play","command":{"operation":"stop"}}),
            json!({"kind":"clear_profiler_samples"}),
            json!({"kind":"inspect"}),
            inspect.clone(),
            collider(true),
            json!({"kind":"select_scene","scene":"workshop"}),
            inspect.clone(),
            json!({"kind":"select_scene","scene":"physics"}),
            inspect,
            json!({"kind":"inspect_gpu_memory"}),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply.get("error").is_some(), index == 2, "{reply}");
    }
    let no_gpu = &replies[3]["result"];
    assert_eq!(no_gpu["requested"], true);
    assert_eq!(no_gpu["active"], false);
    assert_eq!(no_gpu["availability"]["gpu_timestamps"], false);
    assert!(no_gpu["resources"].is_null());
    assert!(no_gpu["gpu_memory"].is_null());
    assert!(no_gpu["summary"]["gpu_viewport_ns"].is_null());
    assert!(
        no_gpu["logs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["level"] == "error")
    );
    let solid = &replies[7]["result"];
    let wires = &replies[9]["result"];
    assert_eq!(solid["tick"], wires["tick"]);
    assert_ne!(
        solid["projected_geometry_hash"],
        wires["projected_geometry_hash"]
    );
    assert_eq!(solid, &replies[12]["result"]);
    let physics = &replies[10]["result"];
    assert_eq!(physics["availability"]["collider_overlay"], true);
    assert_eq!(physics["collider_overlay"], true);
    assert_eq!(replies[15]["result"]["revision"], 0);
    assert_eq!(replies[15]["result"]["dirty"], false);
    assert_eq!(replies[16]["result"]["sample_count"], 0);
    assert_eq!(
        replies[19]["result"]["availability"]["collider_overlay"],
        false
    );
    assert_eq!(replies[19]["result"]["collider_overlay"], false);
    assert_eq!(replies[21]["result"]["collider_overlay"], true);
    assert!(replies[22]["result"].is_null());
    assert_eq!(fs::read(&manifest)?, original);
    Ok(())
}

#[test]
fn scene_tabs_and_prefab_actions_work_through_direct_control() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let alternate = root.path().join("prefabs.json");
    write_fixture(&manifest)?;
    let mut project: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    project["default_scene"] = json!("legacy-view");
    project["scenes"].as_array_mut().unwrap().push(json!({
        "id":"legacy-view","title":"Legacy triangle","background":[0,0,0],
        "geometry":{"type":"triangle"},
    }));
    fs::write(&manifest, serde_json::to_vec(&project)?)?;
    let invoke = |action, mut edit: Value| {
        edit["command"] = json!(action);
        json!({"kind":"invoke","action":action,"edit":edit})
    };
    let replies = request_all(
        root.path(),
        &[
            json!({"kind":"inspect"}),
            invoke(
                "capture_prefab",
                json!({"scene":"workshop","prefab":"assembly","entities":["root"]}),
            ),
            invoke(
                "create_scene",
                json!({"id":"instances","title":"Instances"}),
            ),
            json!({"kind":"select_prefab","prefab":"assembly"}),
            invoke(
                "instantiate_prefab",
                json!({"scene":"instances","prefab":"assembly","instance":"copy-a","parent":null}),
            ),
            invoke(
                "instantiate_prefab",
                json!({"scene":"instances","prefab":"assembly","instance":"copy-b","parent":"copy-a"}),
            ),
            json!({"kind":"inspect_prefabs","prefab":"assembly"}),
            json!({"kind":"inspect"}),
            json!({"kind":"close_scene_tab","scene":"instances"}),
            json!({"kind":"inspect"}),
            json!({"kind":"save_as","path":alternate}),
            json!({"kind":"select_scene","scene":"legacy-view"}),
            invoke(
                "instantiate_prefab",
                json!({"scene":"instances","prefab":"assembly","instance":"copy-c","parent":null}),
            ),
            json!({"kind":"inspect"}),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert!(replies[0]["result"]["active_entity"].is_null());
    assert_eq!(replies[13]["result"]["scene"]["id"], "legacy-view");
    let prefabs = &replies[6]["result"];
    assert_eq!(prefabs["selected"], "assembly");
    assert_eq!(prefabs["definition"]["entities"][1]["id"], "child");
    assert_eq!(prefabs["instances"][0]["placement"]["anchor"], "copy-a");
    assert_eq!(prefabs["instances"][1]["placement"]["anchor"], "copy-b");
    assert_eq!(
        prefabs["instances"][0]["members"][1]["resolved"]["name"],
        "Cube"
    );
    assert_ne!(
        prefabs["instances"][0]["members"][1]["entity"],
        prefabs["instances"][1]["members"][1]["entity"]
    );
    assert_eq!(
        replies[7]["result"]["scene_tabs"],
        json!(["legacy-view", "instances"])
    );
    assert_eq!(replies[9]["result"]["scene_tabs"], json!(["legacy-view"]));
    assert_eq!(replies[9]["result"]["scene"]["id"], "legacy-view");
    let reopened = request_all(
        &alternate,
        &[
            json!({"kind":"select_scene","scene":"instances"}),
            json!({"kind":"inspect_prefabs","prefab":"assembly"}),
        ],
    )?;
    assert_eq!(reopened[1]["result"]["instances"], prefabs["instances"]);
    assert_eq!(reopened[1]["result"]["definition"], prefabs["definition"]);
    Ok(())
}

#[test]
fn play_steps_deterministically_and_restores_the_authored_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let mut project: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    project["scenes"].as_array_mut().unwrap().push(json!({
        "id": "spin",
        "title": "Spinning cube",
        "background": [0.0, 0.0, 0.0],
        "geometry": {"type": "cube", "spin_radians_per_second": 0.72}
    }));
    let original = serde_json::to_vec(&project)?;
    fs::write(&manifest, &original)?;
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let frame = json!({"kind":"inspect_play_frame"});
    let replies = request_all(
        root.path(),
        &[
            json!({"kind":"select_scene","scene":"spin"}),
            json!({"kind":"invoke","action":"set_scene_title","edit":{
                "command":"set_scene_title","scene":"spin","title":"Edited"
            }}),
            json!({"kind":"inspect"}),
            json!({"kind":"begin_edit"}),
            play("start"),
            json!({"kind":"cancel_edit"}),
            play("start"),
            play("step"),
            play("pause"),
            frame.clone(),
            json!({"kind":"begin_edit"}),
            json!({"kind":"select_scene","scene":"workshop"}),
            play("step"),
            frame.clone(),
            json!({"kind":"play","command":{"operation":"advance","ticks":4}}),
            frame.clone(),
            json!({"kind":"game_view","command":{"operation":"orbit","yaw":0.65,"pitch":0.0}}),
            frame.clone(),
            play("stop"),
            json!({"kind":"inspect"}),
            play("start"),
            play("pause"),
            json!({"kind":"play","command":{"operation":"advance","ticks":5}}),
            frame,
            play("stop"),
            json!({"kind":"invoke","action":"undo"}),
            json!({"kind":"inspect"}),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(
            reply.get("error").is_some(),
            [4, 7, 10, 11].contains(&index),
            "{reply}"
        );
    }
    let before = &replies[2]["result"];
    let after = &replies[19]["result"];
    assert_eq!(before["revision"], 1);
    assert_eq!(after["revision"], before["revision"]);
    assert_eq!(after["scene"], before["scene"]);
    assert_eq!(after["viewport"]["camera"], before["viewport"]["camera"]);
    assert_eq!(after["dirty"], true);
    assert_eq!(after["play"]["mode"], "editing");
    assert_eq!(replies[6]["result"]["mode"], "playing");
    assert_eq!(replies[8]["result"]["mode"], "paused");
    assert_eq!(replies[12]["result"]["tick"], 1);
    assert_eq!(replies[14]["result"]["tick"], 5);
    let hash = |i: usize| &replies[i]["result"]["projected_geometry_hash"];
    assert_ne!(hash(9), hash(13));
    assert_ne!(hash(13), hash(15));
    assert_ne!(hash(15), hash(17));
    assert_eq!(hash(15), hash(23));
    assert_eq!(replies[26]["result"]["revision"], 0);
    assert_eq!(replies[26]["result"]["dirty"], false);
    assert_eq!(fs::read(&manifest)?, original);
    Ok(())
}

#[test]
fn stdio_controls_the_authoring_session_and_saves_the_result() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let moved = json!({
        "command": "set_entity_transform", "scene": "workshop", "entity": "child",
        "transform": {"translation": [0.25, 0.0, 0.0]}
    });
    let mut invalid = moved.clone();
    invalid["entity"] = json!("missing");
    let requests = [
        json!({"kind":"select_entity","entity":"child"}),
        json!({"kind":"begin_edit"}),
        json!({"kind":"preview_edit","edits":[&moved]}),
        json!({"kind":"preview_edit","edits":[&invalid]}),
        json!({"kind":"cancel_edit"}),
        json!({"kind":"inspect"}),
        json!({"kind":"begin_edit"}),
        json!({"kind":"preview_edit","edits":[&moved]}),
        json!({"kind":"commit_edit"}),
        json!({"kind":"invoke","action":"undo"}),
        json!({"kind":"inspect"}),
        json!({"kind":"invoke","action":"redo"}),
        json!({"kind":"invoke","action":"save"}),
        json!({"kind":"set_panel","panel":"console","visible":false}),
        json!({"kind":"set_shortcut","action":"undo","chord":"Command+U"}),
        json!({"kind":"save_layout"}),
        json!({"kind":"inspect"}),
        json!({"kind":"actions"}),
    ];
    let replies = request_all(root.path(), &requests)?;
    for (id, reply) in replies.iter().enumerate() {
        assert_eq!(reply["id"], id);
        assert_eq!(reply.get("error").is_some(), id == 3, "{reply}");
    }
    assert_eq!(replies[5]["result"]["revision"], 0);
    assert_eq!(replies[5]["result"]["dirty"], false);
    assert_eq!(replies[8]["result"]["changed"], true);
    assert_eq!(replies[10]["result"]["revision"], 0);
    let status = &replies[16]["result"];
    assert_eq!(status["revision"], 1);
    assert_eq!(status["saved_revision"], 1);
    assert_eq!(status["dirty"], false);
    assert_eq!(status["active_entity"], "child");
    assert!(root.path().join(".zeph-editor-layout.json").is_file());
    assert!(root.path().join(".zeph-editor-keymap.json").is_file());
    let saved: Value = serde_json::from_slice(&fs::read(manifest)?)?;
    let entity = &saved["scenes"][0]["geometry"]["entities"][1];
    assert_eq!(entity["parent"], "root");
    assert_eq!(entity["transform"]["translation"], json!([0.25, 0.0, 0.0]));
    Ok(())
}

#[test]
fn typed_camera_transform_and_document_operations_share_the_editor_state() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let original = root.path().join("project.json");
    let alternate = root.path().join("alternate.json");
    write_fixture(&original)?;
    let original_bytes = fs::read(&original)?;
    let requests = [
        json!({"kind":"select_entity","entity":"child"}),
        json!({"kind":"navigate","command":{"operation":"frame_selection"}}),
        json!({"kind":"navigate","command":{"operation":"orthographic"}}),
        json!({"kind":"pick","cursor":[480.0,300.0]}),
        json!({"kind":"inspect"}),
        json!({"kind":"set_transform_settings","settings":{
            "tool":"rotate","space":"local","snap":{"enabled":true,"rotation_degrees":15.0}
        }}),
        json!({"kind":"transform_selection","operation":{"kind":"rotate","axis":2,"degrees":31.0}}),
        json!({"kind":"transform_selection","operation":{"kind":"scale","factors":[1.5,1.5,1.5]}}),
        json!({"kind":"open_document","path":&original}),
        json!({"kind":"open_document","path":root.path().join("missing.json"),"unsaved":"discard"}),
        json!({"kind":"save_as","path":&alternate}),
        json!({"kind":"invoke","action":"set_project_title","edit":{"command":"set_project_title","title":"Recover me"}}),
        json!({"kind":"invoke","action":"write_recovery_draft"}),
        json!({"kind":"open_document","path":&original,"unsaved":"discard"}),
        json!({"kind":"inspect"}),
        json!({"kind":"open_document","path":&alternate}),
        json!({"kind":"invoke","action":"restore_recovery_draft"}),
        json!({"kind":"inspect"}),
        json!({"kind":"open_document","path":&original,"unsaved":"discard"}),
        json!({"kind":"open_document","path":&alternate}),
        json!({"kind":"invoke","action":"restore_recovery_draft"}),
        json!({"kind":"inspect"}),
    ];
    let replies = request_all_with_state(&original, Some(state.path()), &requests)?;
    for (id, reply) in replies.iter().enumerate() {
        assert_eq!(reply.get("error").is_some(), matches!(id, 8 | 9), "{reply}");
    }
    assert_eq!(replies[3]["result"]["hit"], "child");
    assert_eq!(
        replies[4]["result"]["viewport"]["camera"]["projection"],
        "orthographic"
    );
    assert_eq!(replies[4]["result"]["dirty"], false);
    assert_eq!(replies[7]["result"]["revision"], 2);
    assert_eq!(replies[14]["result"]["project"]["title"], "Project");
    assert_eq!(
        replies[14]["result"]["viewport"]["camera"]["projection"],
        "perspective"
    );
    for reply in [&replies[17], &replies[21]] {
        let recovered = &reply["result"];
        assert_eq!(recovered["project"]["title"], "Recover me");
        assert_eq!(recovered["dirty"], true);
    }
    assert_eq!(fs::read(original)?, original_bytes);
    assert!(
        !root
            .path()
            .join("alternate.json.zeph-editor-draft")
            .exists()
    );
    let saved: Value = serde_json::from_slice(&fs::read(alternate)?)?;
    let transform = &saved["scenes"][0]["geometry"]["entities"][1]["transform"];
    assert!((transform["rotation_degrees"][2].as_f64().unwrap() - 30.0).abs() < 1e-4);
    for value in transform["scale"].as_array().unwrap() {
        assert!((value.as_f64().unwrap() - 1.5).abs() < 1e-4);
    }
    Ok(())
}
