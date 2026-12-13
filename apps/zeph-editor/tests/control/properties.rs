use super::*;

#[test]
fn property_control_validates_revision_and_commits_one_undo() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let manifest = directory.path().join("project.json");
    write_fixture(&manifest)?;
    let mut document: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    document["scenes"][0]["geometry"]["entities"][1]["components"] =
        json!([{"type":"zeph/outline","version":1}]);
    fs::write(&manifest, serde_json::to_vec(&document)?)?;

    let inspect =
        || json!({"kind":"inspect_properties","target":{"scene":"workshop","entity":"child"}});
    let set = |revision, width| {
        json!({"kind":"set_properties","patch":{
            "revision":revision,"edits":[
                {"scene":"workshop","entities":["child"],"component":"zeph/transform",
                    "fields":{"translation":[1,2,3]}},
                {"scene":"workshop","entities":["child"],"component":"zeph/outline",
                    "fields":{"width":width}}
            ]
        }})
    };
    let replies = request_all(
        &manifest,
        &[
            json!({"kind":"inspect_properties"}),
            inspect(),
            set(0, 9),
            inspect(),
            set(0, 7),
            set(0, 5),
            inspect(),
            json!({"kind":"invoke","action":"undo"}),
            inspect(),
            json!({"kind":"invoke","action":"redo"}),
            inspect(),
        ],
    )?;
    assert!(
        replies[0]["result"]["types"]
            .as_array()
            .is_some_and(|types| types.iter().any(|schema| schema["id"] == "zeph/outline"))
    );
    assert!(
        replies[2]["error"]
            .as_str()
            .is_some_and(|e| e.contains("finite number in 1..=8"))
    );
    assert!(
        replies[5]["error"]
            .as_str()
            .is_some_and(|e| e.contains("stale"))
    );
    assert_eq!(replies[4]["result"], json!({"revision":1,"changed":true}));
    for (index, revision, x, width) in [
        (1, 0, 0.0, 3.0),
        (3, 0, 0.0, 3.0),
        (6, 1, 1.0, 7.0),
        (8, 0, 0.0, 3.0),
        (10, 1, 1.0, 7.0),
    ] {
        let result = &replies[index]["result"];
        assert_eq!(result["revision"], revision, "response {index}: {result}");
        assert_eq!(result["editing"], false);
        assert_eq!(
            result["components"]["zeph/transform"]["fields"]["translation"]["value"][0],
            x
        );
        assert_eq!(
            result["components"]["zeph/outline"]["fields"]["width"]["value"],
            width
        );
    }
    Ok(())
}

#[test]
fn stale_script_override_survives_rejected_batch_and_reset_undo() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let manifest = directory.path().join("project.json");
    write_fixture(&manifest)?;
    let key = "script_property/script/probe/target";
    let link = json!({"type":"entity","value":"root"});
    let mut document: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    document["scenes"][0]["geometry"]["entities"][1]["components"] = json!([{
        "type":"zeph/luau-script","version":1,"required":true,
        "fields":{"source":"script/probe",(key):link}
    }]);
    let saved = serde_json::to_vec(&document)?;
    fs::write(&manifest, &saved)?;
    let script = directory.path().join("assets/script/probe.luau");
    fs::create_dir_all(script.parent().unwrap())?;
    let source = r#"--@property {"name":"target","type":"number","default":1}
return function() return {} end
"#;
    fs::write(&script, source)?;

    let inspect =
        || json!({"kind":"inspect_properties","target":{"scene":"workshop","entity":"child"}});
    let edit = |value: Value| {
        json!({"scene":"workshop","entities":["child"],"component":"zeph/luau-script",
            "fields":{(key):value}})
    };
    let replies = request_all(
        &manifest,
        &[
            inspect(),
            json!({"kind":"set_properties","patch":{"revision":0,"edits":[
                {"scene":"workshop","entities":["child"],"component":"zeph/transform",
                    "fields":{"translation":[1,2,3]}},
                edit(link.clone())
            ]}}),
            inspect(),
            json!({"kind":"set_properties","patch":{"revision":0,"edits":[edit(Value::Null)]}}),
            inspect(),
            json!({"kind":"invoke","action":"undo"}),
            inspect(),
            json!({"kind":"invoke","action":"redo"}),
            inspect(),
        ],
    )?;
    let before = &replies[0]["result"];
    let component = &before["components"]["zeph/luau-script"];
    let field = &component["fields"][key];
    assert_eq!(before["revision"], 0);
    assert_eq!(field["value"], 1.0);
    assert_eq!(field["authored"], true);
    assert_eq!(field["origin"], "authored");
    assert_eq!(field["stale"], true);
    assert_eq!(component["stored_fields"][key], link);
    assert!(
        replies[1]["error"]
            .as_str()
            .is_some_and(|error| error.contains("declared type or bounds"))
    );
    assert_eq!(&replies[2]["result"], before);
    assert_eq!(replies[3]["result"], json!({"revision":1,"changed":true}));
    let reset = &replies[4]["result"];
    let component = &reset["components"]["zeph/luau-script"];
    let field = &component["fields"][key];
    assert_eq!(reset["revision"], 1);
    assert_eq!(field["value"], 1.0);
    assert_eq!(field["authored"], false);
    assert!(field.get("stale").is_none());
    assert!(component["stored_fields"].get(key).is_none());
    assert_eq!(&replies[6]["result"], before);
    assert_eq!(&replies[8]["result"], reset);
    assert_eq!(fs::read(&manifest)?, saved);
    assert_eq!(fs::read_to_string(&script)?, source);
    Ok(())
}
