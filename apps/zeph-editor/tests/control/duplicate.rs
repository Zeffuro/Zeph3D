use super::*;

#[test]
fn duplicate_selection_remaps_hierarchy_and_restores_it_with_undo() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let manifest = temp.path().join("project.json");
    write_fixture(&manifest)?;
    let alternate = temp.path().join("copy.json");
    let requests = [
        json!({"kind":"select_entity","entity":"root"}),
        json!({"kind":"select_entity","entity":"child","additive":true}),
        json!({"kind":"invoke","action":"duplicate_entities"}),
        json!({"kind":"inspect"}),
        json!({"kind":"invoke","action":"undo"}),
        json!({"kind":"inspect"}),
        json!({"kind":"invoke","action":"redo"}),
        json!({"kind":"save_as","path":alternate}),
        json!({"kind":"inspect"}),
    ];
    let replies = request_all(&manifest, &requests)?;
    assert!(
        replies.iter().all(|reply| reply.get("error").is_none()),
        "{replies:?}"
    );
    let inspect = |index: usize| &replies[index]["result"];
    let after = inspect(3);
    let rows = after["scene"]["geometry"]["entities"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[2]["id"], "root-copy");
    assert_eq!(rows[3]["id"], "child-copy");
    assert_eq!(rows[3]["parent"], "root-copy");
    assert_eq!(rows[3]["visual"], rows[1]["visual"]);
    assert_eq!(after["selected_entities"], json!(["root-copy"]));
    assert_eq!(inspect(5)["dirty"], false);
    assert_eq!(
        inspect(5)["scene"]["geometry"]["entities"],
        json!(&rows[..2])
    );
    assert_eq!(inspect(8)["dirty"], false);
    let reopened = request_all(&alternate, &[json!({"kind":"inspect"})])?;
    assert_eq!(reopened[0]["result"]["scene"], after["scene"]);
    Ok(())
}
