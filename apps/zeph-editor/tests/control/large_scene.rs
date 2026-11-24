use super::{Context, Result, Value, fs, json, request_all};

#[test]
fn large_authored_hierarchy_keeps_reparent_and_save_atomic() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let count = zeph_render::MAX_SCENE_ENTITIES;
    let destination = format!("node-{}", count - 1);
    let leaf = format!("node-{}", count - 2);
    let mut entities = Vec::with_capacity(count);
    entities.push(json!({"id":"node-0","name":"Root"}));
    for index in 1..count - 1 {
        entities.push(json!({
            "id":format!("node-{index}"),
            "name":format!("Node {index}"),
            "parent":format!("node-{}", (index - 1) / 8),
        }));
    }
    entities[count - 2]["visual"] = json!({"type":"cube"});
    entities.push(json!({
        "id":destination,"name":"Destination","transform":{"translation":[2.0,0.0,0.0]}
    }));
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Large hierarchy","default_scene":"workshop",
            "scenes":[{
                "id":"workshop","title":"Workshop","background":[0.0,0.0,0.0],
                "geometry":{"type":"entities","entities":entities},
            }],
        }))?,
    )?;
    let reparent = |entity: &str, parent: &str| {
        json!({"kind":"invoke","action":"reparent_entity","edit":{
            "command":"reparent_entity","scene":"workshop","entity":entity,"parent":parent,
            "mode":"keep_world"
        }})
    };
    let replies = request_all(
        &manifest,
        &[
            json!({"kind":"select_entity","entity":leaf}),
            reparent("node-0", &leaf),
            json!({"kind":"invoke","action":"create_entity","edit":{
                "command":"create_entity","scene":"workshop","entity":{"id":"extra","name":"Extra"}
            }}),
            reparent(&leaf, &destination),
            json!({"kind":"invoke","action":"undo"}),
            json!({"kind":"inspect"}),
            json!({"kind":"invoke","action":"redo"}),
            json!({"kind":"invoke","action":"save"}),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(
            reply.get("error").is_some(),
            matches!(index, 1 | 2),
            "reply {index}"
        );
    }
    assert!(replies[1]["error"].as_str().unwrap().contains("cycle"));
    assert!(
        replies[2]["error"]
            .as_str()
            .unwrap()
            .contains(&count.to_string())
    );
    assert_eq!(replies[5]["result"]["revision"], 0);
    assert_eq!(replies[5]["result"]["dirty"], false);
    let saved: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    let rows = saved["scenes"][0]["geometry"]["entities"]
        .as_array()
        .context("missing hierarchy")?;
    assert_eq!(rows.len(), count);
    let row = rows
        .iter()
        .find(|row| row["id"] == leaf)
        .context("missing reparented leaf")?;
    assert_eq!(row["parent"], destination);
    assert_eq!(row["transform"]["translation"], json!([-2.0, 0.0, 0.0]));
    let result = request_all(
        &manifest,
        &[
            json!({"kind":"select_entity","entity":leaf}),
            json!({"kind":"inspect"}),
        ],
    )?;
    assert!(result[0].get("error").is_none());
    assert_eq!(result[1]["result"]["active_entity"], leaf);
    assert_eq!(result[1]["result"]["dirty"], false);
    Ok(())
}
