use super::{Mcp, PROJECT, Result, Value, fs, inspect_cli, json};

#[test]
fn luau_script_override_discovery_tracks_the_current_declaration() -> Result<()> {
    check_declarations("zeph/luau-script", "script/probe")
}

#[test]
fn rust_script_override_discovery_tracks_the_current_declaration() -> Result<()> {
    check_declarations("zeph/wasm-script", "plugin/probe")
}

#[test]
fn stale_script_override_reports_the_inherited_instances_own_target() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let manifest = dir.path().join("project.json");
    let component = "zeph/luau-script";
    let key = "script_property/script/probe/target";
    let mut project: Value = serde_json::from_str(PROJECT)?;
    project["prefabs"] = json!({"kit":{"version":1,"entities":[
        {"id":"door","name":"Door"},
        {"id":"owner","name":"Owner","components":[{"type":component,"version":1,
            "fields":{"source":"script/probe",(key):{"type":"entity","value":"door"}}}]}
    ]}});
    let geometry = &mut project["scenes"][0]["geometry"];
    geometry["entities"] = json!([{"id":"a","name":"First"},{"id":"b","name":"Second"}]);
    geometry["prefab_instances"] =
        json!([{"anchor":"a","prefab":"kit"},{"anchor":"b","prefab":"kit"}]);
    let bytes = serde_json::to_vec(&project)?;
    fs::write(&manifest, &bytes)?;
    fs::create_dir_all(dir.path().join("assets/script"))?;
    fs::write(
        dir.path().join("assets/script/probe.luau"),
        r#"--@property {"name":"target","type":"number","default":1}
return function() return {} end"#,
    )?;
    let session = zeph_render::editing::EditSession::load(&manifest)?;
    let scene = session.project().scenes[0].entities().unwrap();
    let mut mcp = Mcp::open(&manifest)?;
    mcp.initialize()?;
    for anchor in ["a", "b"] {
        let member = |name| {
            scene
                .entities
                .iter()
                .find(|e| e.name == name && e.parent.as_deref() == Some(anchor))
                .unwrap()
        };
        let owner = &member("Owner").id;
        let door = &member("Door").id;
        let cli = inspect_cli(&manifest, Some(owner))?;
        let result = mcp.call("inspect_properties", json!({"scene":"main","entity":owner}))?;
        assert_eq!(result["structuredContent"], cli);
        let record = &cli["components"][component];
        assert_eq!(record["fields"][key]["origin"], "inherited");
        assert_eq!(record["fields"][key]["stale"], true);
        assert_eq!(
            record["stored_fields"][key],
            json!({"type":"entity","value":door})
        );
    }
    mcp.close()?;
    assert_eq!(fs::read(&manifest)?, bytes);
    Ok(())
}

fn check_declarations(component: &str, source: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let manifest = dir.path().join("project.json");
    let asset = dir.path().join("assets").join(source);
    fs::create_dir_all(asset.parent().unwrap())?;
    let key = |name: &str| format!("script_property/{source}/{name}");
    let door = json!({"type":"entity","value":"door"});
    let unassigned = json!({"type":"entity","value":null});
    let texture = json!({"type":"asset","value":"texture/wall"});
    let mut project: Value = serde_json::from_str(PROJECT)?;
    let entities = project["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap();
    entities.push(json!({"id":"door","name":"Door"}));
    entities[0]["components"] = json!([{"type":component,"version":1,"fields":{
        "source":source, (key("target")):door, (key("unassigned")):unassigned,
        (key("same")):1, (key("limit")):8, (key("image")):texture
    }}]);
    let bytes = serde_json::to_vec(&project)?;
    fs::write(&manifest, &bytes)?;

    let inspect = |declaration: &str| -> Result<Value> {
        let header = format!(
            r#"--@property {{"name":"unassigned","type":"entity","default":null}}
--@property {{"name":"same","type":"number","default":1}}
--@property {{"name":"limit","type":"number","default":1,"max":5}}
--@property {{"name":"image","type":"asset","asset_kind":"mesh","default":null}}
--@property {{"name":"missing","type":"entity","default":null}}
{declaration}
"#
        );
        if component == "zeph/wasm-script" {
            let wasm = zeph_render::pack_rust_script_properties(
                &header.replace("--@", "//@"),
                b"\0asm\x01\0\0\0",
            )?;
            fs::write(asset.with_extension("wasm"), wasm)?;
        } else {
            fs::write(
                asset.with_extension("luau"),
                header + "return function() return {} end\n",
            )?;
        }
        let cli = inspect_cli(&manifest, Some("actor"))?;
        let mut mcp = Mcp::open(&manifest)?;
        mcp.initialize()?;
        let result = mcp.call(
            "inspect_properties",
            json!({"scene":"main","entity":"actor"}),
        )?;
        mcp.close()?;
        assert_eq!(result["structuredContent"], cli);
        assert_eq!(fs::read(&manifest)?, bytes);
        let record = &cli["components"][component];
        assert!(record["script_schema_error"].is_null(), "{record}");
        Ok(record.clone())
    };

    let active = r#"--@property {"name":"target","type":"entity","default":null}"#;
    let target = key("target");
    let before = inspect(active)?;
    assert_eq!(before["fields"][&target]["value"], door);
    assert!(before["stored_fields"].get(&target).is_none());
    let changed = inspect(r#"--@property {"name":"target","type":"number","default":1}"#)?;
    let fields = &changed["fields"];
    assert_eq!(fields[&target]["value"], 1.0);
    assert_eq!(fields[&target]["authored"], true);
    assert_eq!(fields[&target]["origin"], "authored");
    assert_eq!(changed["stored_fields"][&target], door);
    assert_eq!(changed["stored_fields"][key("image")], texture);
    assert_eq!(changed["stored_fields"][key("limit")], 8);
    for name in ["target", "image", "limit"] {
        assert_eq!(fields[key(name)]["stale"], true);
        assert_eq!(
            fields[key(name)]["value"],
            fields[key(name)]["schema"]["default"]
        );
    }
    assert_eq!(fields[key("unassigned")]["value"], unassigned);
    for name in ["same", "unassigned", "missing"] {
        assert_eq!(fields[key(name)]["authored"], name != "missing");
        assert!(fields[key(name)].get("stale").is_none());
        assert!(changed["stored_fields"].get(key(name)).is_none());
    }
    let removed = inspect("")?;
    assert!(removed["fields"].get(&target).is_none());
    assert_eq!(removed["stored_fields"][&target], door);
    assert_eq!(inspect(active)?, before);
    Ok(())
}
