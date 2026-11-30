use super::*;

const SAMPLE: &[u8] =
    include_bytes!("../../../../projects/showcase/source/survey-tools.zephextension.json");
const OWNER: &str = "survey-tools";
const COMMAND: &str = "survey-tools/place-beacon";
const DOCK: &str = "survey-tools/survey";
const ASSET: &str = "assets/plugin/survey-tools/v1.wasm";
const MANIFEST: &str = ".zeph-editor-extensions/survey-tools.json";

fn fixture() -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    write_fixture(&root.path().join("project.json"))?;
    fs::write(root.path().join("package.json"), SAMPLE)?;
    Ok(root)
}

fn install() -> Value {
    json!({"kind":"install_extension_package","path":"package.json"})
}

fn invoke(action: &str) -> Value {
    json!({"kind":"invoke","action":action})
}

fn enable(owner: &str, enabled: bool) -> Value {
    json!({"kind":"set_extension_enabled","owner":owner,"enabled":enabled})
}

fn inspect() -> Value {
    json!({"kind":"inspect_extensions"})
}

fn play(operation: &str) -> Value {
    json!({"kind":"play","command":{"operation":operation}})
}

fn assert_success(replies: &[Value]) {
    for reply in replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
}

fn owner_active(result: &Value, owner: &str) -> bool {
    result["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["owner"] == owner && row["active"] == true)
}

fn package_entity(scene: &Value) -> Option<&Value> {
    scene["scene"]["geometry"]["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entity| entity["id"] == "survey-tools-1")
}

#[test]
fn extension_package_preserves_undo_layout_and_typed_behavior_across_reopen() -> Result<()> {
    let root = fixture()?;
    let path = root.path();
    let state = path.join("editor-state");
    let panel = json!({"plugin":DOCK});
    let replies = request_all_with_state(
        path,
        Some(&state),
        &[
            install(),
            inspect(),
            json!({"kind":"activate_panel","panel":panel}),
            json!({"kind":"save_layout"}),
            invoke(COMMAND),
            json!({"kind":"inspect"}),
            invoke("undo"),
            json!({"kind":"inspect"}),
            invoke("redo"),
            invoke("save"),
        ],
    )?;
    assert_success(&replies);
    assert!(owner_active(&replies[1]["result"], OWNER));
    assert!(package_entity(&replies[5]["result"]).is_some());
    assert!(package_entity(&replies[7]["result"]).is_none());
    assert!(path.join(ASSET).is_file());
    fs::remove_file(path.join("package.json"))?;

    let project_path = path.join("project.json");
    let mut project: Value = serde_json::from_slice(&fs::read(&project_path)?)?;
    let entity = project["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["id"] == "survey-tools-1")
        .unwrap();
    let fields = &mut entity["components"][0]["fields"];
    assert_eq!(fields["source"], "plugin/survey-tools/v1");
    fields["script_property/plugin/survey-tools/v1/height"] = json!(2.75);
    fields["script_property/plugin/survey-tools/v1/retired_height"] = json!(99);
    fs::write(&project_path, serde_json::to_vec(&project)?)?;
    let saved = fs::read(&project_path)?;

    let reopened = request_all_with_state(
        path,
        Some(&state),
        &[
            json!({"kind":"inspect"}),
            inspect(),
            enable("showcase-tools", false),
            inspect(),
            enable("showcase-tools", true),
            inspect(),
            enable(OWNER, false),
            inspect(),
            play("start"),
            play("pause"),
            play("step"),
            json!({"kind":"inspect_play_positions"}),
            play("stop"),
        ],
    )?;
    assert_success(&reopened);
    assert!(
        reopened[0]["result"]["panels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| { row["panel"] == panel && row["visible"] == true })
    );
    assert!(owner_active(&reopened[1]["result"], OWNER));
    assert!(!owner_active(&reopened[3]["result"], OWNER));
    assert!(owner_active(&reopened[5]["result"], OWNER));
    assert!(!owner_active(&reopened[7]["result"], OWNER));
    let positions = reopened[11]["result"]["positions"].as_array().unwrap();
    assert!(
        positions
            .iter()
            .any(|position| position["entity"] == "survey-tools-1"
                && position["after"] == json!([0.0, 2.75, 0.0]))
    );
    assert_eq!(fs::read(&project_path)?, saved);

    let disabled = request_all(
        path,
        &[inspect(), invoke(COMMAND), enable(OWNER, true), inspect()],
    )?;
    assert!(!owner_active(&disabled[0]["result"], OWNER));
    assert!(disabled[1]["error"].is_string());
    assert_success(&disabled[2..]);
    assert!(owner_active(&disabled[3]["result"], OWNER));

    fs::remove_file(path.join(MANIFEST))?;
    let missing = request_all(
        path,
        &[
            inspect(),
            play("start"),
            play("pause"),
            play("step"),
            json!({"kind":"inspect_play_positions"}),
            play("stop"),
        ],
    )?;
    assert_success(&missing);
    assert!(!owner_active(&missing[0]["result"], OWNER));
    assert_eq!(
        missing[4]["result"]["positions"],
        reopened[11]["result"]["positions"]
    );
    assert_eq!(fs::read(project_path)?, saved);
    Ok(())
}

#[test]
fn extension_package_rejects_activation_and_wasm_asset_collisions() -> Result<()> {
    let root = fixture()?;
    let path = root.path();
    let package: Value = serde_json::from_slice(SAMPLE)?;
    for (key, value, error) in [
        (
            "engine",
            json!({"min":[99,0,0],"before":[100,0,0]}),
            "excludes Zeph3D",
        ),
        (
            "requires",
            json!([{"owner":"showcase-tools","version":7}]),
            "requires v7",
        ),
        (
            "runtime",
            json!({"abi":1,"wasm":[0,97,115,109,1,0,0,0]}),
            "ABI version",
        ),
        (
            "capabilities",
            json!(["read_scene", "create_entity"]),
            "Capabilities must match",
        ),
    ] {
        let mut invalid = package.clone();
        invalid[key] = value;
        fs::write(path.join("package.json"), serde_json::to_vec(&invalid)?)?;
        let replies = request_all(path, &[install(), inspect()])?;
        assert!(
            replies[0]["error"].as_str().unwrap().contains(error),
            "{replies:?}"
        );
        assert!(!owner_active(&replies[1]["result"], OWNER));
        assert!(!path.join(MANIFEST).exists());
    }
    fs::write(path.join("package.json"), SAMPLE)?;
    let asset = path.join(ASSET);
    fs::create_dir_all(asset.parent().unwrap())?;
    let existing = include_bytes!("../../../../projects/showcase/assets/plugin/shuttle.wasm");
    fs::write(&asset, existing)?;
    let replies = request_all(
        path,
        &[install(), invoke(COMMAND), json!({"kind":"inspect"})],
    )?;
    assert_success(&replies[..1]);
    assert!(
        replies[1]["error"]
            .as_str()
            .unwrap()
            .contains("different behavior")
    );
    assert_eq!(replies[2]["result"]["revision"], 0);
    assert!(package_entity(&replies[2]["result"]).is_none());
    assert_eq!(fs::read(&asset)?, existing);
    fs::remove_file(asset)?;
    let replies = request_all(path, &[invoke(COMMAND), invoke("undo"), invoke(COMMAND)])?;
    assert_success(&replies);
    assert_eq!(
        fs::read(path.join(ASSET))?,
        serde_json::from_value::<Vec<u8>>(package["runtime"]["wasm"].clone())?
    );
    Ok(())
}

#[test]
fn extension_package_capped_scene_rejects_edit_before_publishing_assets() -> Result<()> {
    let root = fixture()?;
    let path = root.path();
    let project_path = path.join("project.json");
    let mut project: Value = serde_json::from_slice(&fs::read(&project_path)?)?;
    let entities = (0..zeph_render::MAX_SCENE_ENTITIES)
        .map(|i| json!({"id":format!("item-{i}"),"name":format!("Item {i}")}))
        .collect();
    project["scenes"][0]["geometry"]["entities"] = Value::Array(entities);
    let authored = serde_json::to_vec(&project)?;
    fs::write(&project_path, &authored)?;
    let replies = request_all(path, &[install(), invoke(COMMAND), invoke("undo")])?;
    assert_success(&replies[..1]);
    assert!(replies[1]["error"].as_str().unwrap().contains("limited to"));
    assert_success(&replies[2..]);
    assert!(!path.join(ASSET).exists());
    assert_eq!(fs::read(project_path)?, authored);
    Ok(())
}

#[test]
fn extension_package_store_reports_overflow_without_dropping_valid_owners() -> Result<()> {
    let root = fixture()?;
    let path = root.path();
    let manifest = path.join(MANIFEST);
    let installed = manifest.parent().unwrap();
    fs::create_dir(installed)?;
    fs::write(&manifest, SAMPLE)?;
    for i in 0..32 {
        fs::write(installed.join(format!("invalid-{i}.json")), b"invalid JSON")?;
    }
    let mut other: Value = serde_json::from_slice(SAMPLE)?;
    other["owner"] = json!("other");
    other["editor"]["command"] = json!("other/place");
    other["editor"]["dock"] = json!("other/dock");
    fs::write(path.join("package.json"), serde_json::to_vec(&other)?)?;
    let replies = request_all(path, &[inspect(), install(), inspect()])?;
    assert!(owner_active(&replies[0]["result"], OWNER));
    assert_eq!(
        replies[0]["result"]["package_problems"]
            .as_array()
            .unwrap()
            .len(),
        32
    );
    assert!(
        replies[1]["error"]
            .as_str()
            .unwrap()
            .contains("Too many installed")
    );
    assert!(owner_active(&replies[2]["result"], OWNER));
    assert!(!installed.join("other.json").exists());
    Ok(())
}
