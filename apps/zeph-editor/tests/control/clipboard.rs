use super::*;

#[test]
fn typed_clipboard_crosses_editor_processes_and_paste_adds_one_undo() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("source.json");
    let destination = temp.path().join("destination.json");
    write_fixture(&source)?;
    write_fixture(&destination)?;
    let copy = request_all(
        &source,
        &[
            json!({"kind":"select_entity","entity":"root"}),
            json!({"kind":"copy_entities"}),
            json!({"kind":"inspect"}),
        ],
    )?;
    let payload = &copy[1]["result"];
    assert_eq!(payload["version"], 1);
    assert_eq!(copy[2]["result"]["dirty"], false);
    let edited = request_all(
        &destination,
        &[
            json!({"kind":"invoke","action":"paste_entities","edit":{
                "command":"paste_entities","scene":"workshop","clipboard":payload,
            }}),
            json!({"kind":"inspect"}),
            json!({"kind":"invoke","action":"undo"}),
            json!({"kind":"inspect"}),
        ],
    )?;
    assert!(
        edited.iter().all(|reply| reply.get("error").is_none()),
        "{edited:?}"
    );
    let changed = &edited[1]["result"];
    let rows = changed["scene"]["geometry"]["entities"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[2]["id"], "root-copy");
    assert_eq!(rows[3]["parent"], "root-copy");
    assert_eq!(changed["selected_entities"], json!(["root-copy"]));
    assert_eq!(edited[3]["result"]["scene"], copy[2]["result"]["scene"]);
    assert_eq!(edited[3]["result"]["dirty"], false);
    Ok(())
}
