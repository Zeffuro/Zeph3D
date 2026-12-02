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
