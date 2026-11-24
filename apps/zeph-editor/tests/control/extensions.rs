use std::collections::BTreeMap;

use super::*;

#[test]
fn adaptive_resolution_is_a_workspace_preference_with_stable_pick_coordinates() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project.json");
    write_fixture(&project)?;
    let original = fs::read(&project)?;
    let replies = request_all(
        root.path(),
        &[
            json!({"kind":"inspect"}),
            json!({"kind":"set_viewport_resolution","mode":"adaptive"}),
            json!({"kind":"inspect"}),
            json!({"kind":"set_viewport_resolution","mode":"unbounded"}),
            json!({"kind":"inspect_preferences"}),
        ],
    )?;
    assert!(replies[1].get("error").is_none());
    assert!(replies[3]["error"].is_string());
    assert_eq!(replies[4]["result"]["viewport_resolution"], "adaptive");
    let before = &replies[0]["result"];
    let after = &replies[2]["result"];
    assert_eq!(before["viewport"]["resolution_mode"], "fixed");
    assert_eq!(after["viewport"]["resolution_mode"], "adaptive");
    assert_eq!(after["viewport"]["width"], 960);
    assert_eq!(after["viewport"]["height"], 600);
    assert_eq!(after["viewport"]["render_width"], 960);
    assert_eq!(after["viewport"]["render_height"], 600);
    assert_eq!(after["revision"], before["revision"]);
    assert_eq!(after["dirty"], false);
    let reopened = request_all(
        root.path(),
        &[
            json!({"kind":"inspect_preferences"}),
            json!({"kind":"reset_preferences"}),
            json!({"kind":"inspect_preferences"}),
        ],
    )?;
    assert_eq!(reopened[0]["result"]["viewport_resolution"], "adaptive");
    assert_eq!(reopened[2]["result"]["viewport_resolution"], "fixed");
    assert_eq!(fs::read(project)?, original);
    Ok(())
}

#[test]
fn disabling_an_extension_preserves_committed_edits_and_releases_its_panel() -> Result<()> {
    let root = tempfile::tempdir()?;
    write_fixture(&root.path().join("project.json"))?;
    let path = root.path().join(".zeph-editor-preferences.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "version":1,"enabled_extensions":{"future-extension":false},"future_data":{"value":7}
        }))?,
    )?;

    let invoke = || json!({"kind":"invoke","action":"showcase-tools/insert-marker"});
    let panel = || json!({"kind":"activate_panel","panel":"extension_tools"});
    let commands = [
        ("initial", json!({"kind":"inspect_extensions"})),
        ("panel", panel()),
        ("insert", invoke()),
        (
            "property",
            json!({"kind":"set_extension_property","contribution":"showcase-tools/marker-size","value":0.5}),
        ),
        ("aa", json!({"kind":"set_anti_aliasing","mode":"msaa4x"})),
        ("msaa_state", json!({"kind":"inspect"})),
        ("fxaa", json!({"kind":"set_anti_aliasing","mode":"fxaa"})),
        (
            "disable",
            json!({"kind":"set_extension_enabled","owner":"showcase-tools","enabled":false}),
        ),
        ("disabled", json!({"kind":"inspect_extensions"})),
        ("actions", json!({"kind":"actions"})),
        ("absent_panel", panel()),
        ("absent_action", invoke()),
        ("disabled_scene", json!({"kind":"inspect"})),
        ("reset", json!({"kind":"reset_preferences"})),
        ("reset_state", json!({"kind":"inspect_extensions"})),
    ];
    let requests: Vec<_> = commands
        .iter()
        .map(|(_, request)| request.clone())
        .collect();
    let replies = request_all(root.path(), &requests)?;
    let mut results = BTreeMap::new();
    for ((name, _), reply) in commands.into_iter().zip(&replies) {
        if matches!(name, "absent_panel" | "absent_action") {
            assert!(reply["error"].is_string(), "{name} {reply}");
        } else {
            assert!(reply.get("error").is_none(), "{name} {reply}");
            results.insert(name, &reply["result"]);
        }
    }

    assert_eq!(results["initial"]["extensions"][0]["active"], true);
    assert_eq!(results["disabled"]["extensions"][0]["active"], false);
    assert_eq!(results["reset_state"]["extensions"][0]["active"], true);
    assert!(
        results["disabled"]["active_contributions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        results["actions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] != "showcase-tools/insert-marker")
    );
    let scene = results["disabled_scene"];
    assert_eq!(results["msaa_state"]["viewport"]["anti_aliasing"], "msaa4x");
    assert_eq!(scene["viewport"]["anti_aliasing"], "fxaa");
    assert!(
        scene["panels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|panel| panel["panel"] == "extension_tools" && panel["visible"] == false)
    );
    let entities = scene["scene"]["geometry"]["entities"].as_array().unwrap();
    let marker = entities
        .iter()
        .find(|entity| entity["id"] == "showcase-marker-1")
        .unwrap();
    assert_eq!(marker["transform"]["scale"], json!([0.5, 0.5, 0.5]));
    let settings: Value = serde_json::from_slice(&fs::read(path)?)?;
    assert_eq!(settings["viewport_anti_aliasing"], "off");
    assert_eq!(
        settings["enabled_extensions"],
        json!({"future-extension":false})
    );
    assert_eq!(settings["future_data"], json!({"value":7}));
    Ok(())
}
