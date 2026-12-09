use super::*;

#[test]
fn manual_recovery_reuses_its_store_slot_and_rejects_changed_source() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let path = root.path().join("project.json");
    write_fixture(&path)?;
    let original = fs::read(&path)?;
    let edit = |title| {
        json!({"kind":"invoke","action":"set_project_title",
            "edit":{"command":"set_project_title","title":title}})
    };
    let write = json!({"kind":"invoke","action":"write_recovery_draft"});
    let restore = json!({"kind":"invoke","action":"restore_recovery_draft"});
    let requests = [
        edit("First edit"),
        write.clone(),
        edit("Retained edit"),
        write,
    ];
    for reply in request_all_with_state(&path, Some(state.path()), &requests)? {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    let copies = fs::read_dir(state.path().join("recovery-v1"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    let published: Vec<_> = copies
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    assert_eq!(published.len(), 1);
    let retained = fs::read(published[0])?;
    let draft: Value = serde_json::from_slice(&retained)?;
    assert_eq!(draft["version"], 1);
    assert_eq!(draft["manifest"]["title"], "Retained edit");
    assert_eq!(draft["base_hash"].as_str().map(str::len), Some(64));
    assert!(draft["base_modified"].is_object());
    let source = fs::canonicalize(&path)?;
    assert_eq!(draft["source"], serde_json::to_value(source)?);
    assert!(!root.path().join("project.json.zeph-editor-draft").exists());
    assert_eq!(fs::read(&path)?, original);

    let replies = request_all_with_state(
        &path,
        Some(state.path()),
        &[restore.clone(), json!({"kind":"inspect"})],
    )?;
    assert!(replies[0].get("error").is_none(), "{}", replies[0]);
    assert_eq!(replies[1]["result"]["project"]["title"], "Retained edit");
    assert_eq!(replies[1]["result"]["dirty"], true);
    assert_eq!(fs::read(&path)?, original);

    let mut external: Value = serde_json::from_slice(&original)?;
    external["title"] = "External edit".into();
    let external = serde_json::to_vec(&external)?;
    fs::write(&path, &external)?;
    let replies = request_all_with_state(
        &path,
        Some(state.path()),
        &[restore, json!({"kind":"inspect"})],
    )?;
    assert!(replies[0].to_string().contains("recovery base has changed"));
    assert_eq!(replies[1]["result"]["project"]["title"], "External edit");
    assert_eq!(replies[1]["result"]["dirty"], false);
    assert_eq!(fs::read(&path)?, external);
    assert_eq!(fs::read(published[0])?, retained);
    Ok(())
}
