use serde_json::json;

use super::*;

#[test]
fn property_cli_reads_defaults_and_commits_only_valid_batches() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::create_dir_all(root.join("assets/script"))?;
    fs::write(
        root.join("assets/script/probe.luau"),
        r#"--@property {"name":"rate","type":"number_slider","default":1,"min":0,"max":4}
--@property {"name":"target","type":"entity","default":null}
return function() return {} end"#,
    )?;
    let manifest = json!({
        "version":1,"title":"Properties","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{
                "id":"beacon","name":"Beacon","visual":{"type":"cube"},
                "components":[
                    {"type":"zeph/outline","version":1,"fields":{"width":2}},
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/probe"}}
                ]
            }]}}]
    });
    let source = serde_json::to_vec(&manifest)?;
    let project = root.join("project.json");
    fs::write(&project, &source)?;
    let inspect = |path| -> Result<Value> {
        let output = editor(root)
            .args(["inspect-properties", path, "main", "beacon"])
            .output()?;
        assert!(output.status.success(), "{output:?}");
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let output = editor(root).args(["inspect-properties", "."]).output()?;
    assert!(output.status.success(), "{output:?}");
    let schema: Value = serde_json::from_slice(&output.stdout)?;
    let types = schema["types"].as_array().unwrap();
    assert!(types.iter().any(|row| row["id"] == "zeph/transform"));
    assert!(types.iter().any(|row| {
        row["id"] == "zeph/outline"
            && row["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|field| field["id"] == "width")
    }));

    let script_field = "script_property/script/probe/rate";
    let initial = inspect(".")?;
    assert_eq!(initial["revision"], 0);
    assert_eq!(
        initial["components"]["zeph/outline"]["fields"]["width"]["value"],
        2.0
    );
    assert_eq!(
        initial["components"]["zeph/outline"]["fields"]["enabled"]["authored"],
        false
    );
    assert_eq!(
        initial["components"]["zeph/luau-script"]["fields"][script_field]["value"],
        1.0,
    );
    let fields = &initial["components"]["zeph/luau-script"]["fields"];
    for (name, writable) in [("rate", true), ("target", false)] {
        let id = format!("script_property/script/probe/{name}");
        assert_eq!(
            fields[id]["schema"]["runtime"],
            json!({"read":true,"write":writable,"component":"zeph/script-properties","field":name})
        );
    }
    let edit = |component: &str, fields: Value| {
        json!({
            "scene":"main","entities":["beacon"],"component":component,"fields":fields,
        })
    };
    let write = |width: Value, rate: u32, revision: u32| -> Result<_> {
        fs::write(
            root.join("patch.json"),
            serde_json::to_vec(&json!({"revision":revision,"edits":[
                edit("zeph/transform", json!({"translation":[1,2,3]})),
                edit("zeph/outline", json!({"width":width,"enabled":false})),
                edit("zeph/luau-script", json!({ (script_field): rate })),
            ]}))?,
        )?;
        Ok(editor(root)
            .args([
                "set-properties",
                ".",
                "patch.json",
                "--output",
                "result.json",
            ])
            .output()?)
    };
    for (width, rate, revision, message) in [
        (json!(9), 2, 0, "finite number in 1..=8"),
        (Value::Null, 5, 0, "declared type or bounds"),
        (Value::Null, 2, 1, "stale"),
    ] {
        let output = write(width, rate, revision)?;
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
        assert!(!root.join("result.json").exists());
    }

    let output = write(Value::Null, 2, 0)?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?,
        json!({"revision":1,"changed":true})
    );
    let saved = inspect("result.json")?;
    let components = &saved["components"];
    assert_eq!(
        components["zeph/transform"]["fields"]["translation"]["value"],
        json!([1.0, 2.0, 3.0])
    );
    assert_eq!(components["zeph/outline"]["fields"]["width"]["value"], 3.0);
    assert_eq!(
        components["zeph/outline"]["fields"]["enabled"]["value"],
        false
    );
    assert_eq!(
        components["zeph/luau-script"]["fields"][script_field]["value"],
        2.0
    );
    assert_eq!(fs::read(project)?, source);
    Ok(())
}

#[test]
fn property_cli_attaches_structured_components_and_preserves_opaque_records() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let manifest = json!({
        "version":1,"title":"Properties","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{
                "id":"beacon","name":"Beacon","visual":{"type":"cube"},
                "components":[
                    {"type":"vendor/unknown","version":2,"required":false,"fields":{"value":75}}
                ]
            }]}}]
    });
    fs::write(root.join("project.json"), serde_json::to_vec(&manifest)?)?;
    let check = |command: &str, path: &str, extra: &[&str]| -> Result<Value> {
        let output = editor(root).arg(command).arg(path).args(extra).output()?;
        assert!(output.status.success(), "{output:?}");
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let schema = check("inspect-properties", ".", &[])?;
    let types = schema["types"].as_array().unwrap();
    for (component, value_type) in [
        (
            "zeph/animation-state-machine",
            "animation_state_machine_or_graph_binding",
        ),
        (
            "zeph/behavior-state-machine",
            "behavior_state_machine_or_graph_binding",
        ),
        ("zeph/sprite-animation", "sprite_animation"),
        ("zeph/project-shader", "project_shader_binding"),
        ("zeph/box-trigger-3d", "box_trigger_3d"),
    ] {
        let schema = types
            .iter()
            .find(|schema| schema["id"] == component)
            .unwrap();
        assert_eq!(schema["fields"][0]["id"], "definition");
        assert_eq!(schema["fields"][0]["kind"]["value_type"], value_type);
        assert_eq!(
            schema["fields"][0]["runtime"],
            json!({"read":false,"write":false})
        );
    }

    fs::write(
        root.join("patch.json"),
        serde_json::to_vec(&json!({"revision":0,"edits":[
            {"scene":"main","entities":["beacon"],"component":"zeph/outline",
                "present":true,"fields":{"width":5}},
            {"scene":"main","entities":["beacon"],"component":"zeph/box-trigger-3d",
                "present":true,"fields":{"definition":{"membership":[]}}},
            {"scene":"main","entities":["beacon"],"component":"zeph/behavior-state-machine",
                "present":true,"fields":{"definition":null}},
        ]}))?,
    )?;
    check(
        "set-properties",
        ".",
        &["patch.json", "--output", "result.json"],
    )?;
    let inspect = |path| check("inspect-properties", path, &["main", "beacon"]);
    let saved = inspect("result.json")?;
    let components = &saved["components"];
    assert_eq!(
        components["zeph/outline"]["fields"]["width"]["schema"]["runtime"],
        json!({"read":true,"write":true})
    );
    assert_eq!(components["zeph/outline"]["fields"]["width"]["value"], 5.0);
    assert_eq!(
        components["zeph/box-trigger-3d"]["fields"]["definition"]["value"],
        json!({"membership":[]})
    );
    assert!(
        components["zeph/behavior-state-machine"]["fields"]["definition"]["value"]["states"]
            .is_array()
    );
    assert_eq!(components["vendor/unknown"]["schema_available"], false);
    assert_eq!(components["vendor/unknown"]["stored_fields"]["value"], 75);

    fs::write(
        root.join("patch.json"),
        serde_json::to_vec(&json!({"revision":0,"edits":[
            {"scene":"main","entities":["beacon"],"component":"zeph/outline","present":false},
            {"scene":"main","entities":["beacon"],"component":"zeph/box-trigger-3d",
                "fields":{"definition":null}},
        ]}))?,
    )?;
    check(
        "set-properties",
        "result.json",
        &["patch.json", "--output", "reset.json"],
    )?;
    let reset = inspect("reset.json")?;
    assert!(reset["components"].get("zeph/outline").is_none());
    assert_eq!(
        reset["components"]["zeph/box-trigger-3d"]["fields"]["definition"]["value"],
        json!({})
    );
    assert_eq!(
        reset["components"]["vendor/unknown"]["stored_fields"]["value"],
        75
    );
    Ok(())
}
