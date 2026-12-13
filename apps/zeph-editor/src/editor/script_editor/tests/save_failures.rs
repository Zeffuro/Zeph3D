use super::*;

#[test]
fn read_only_script_reports_the_path_and_keeps_a_retryable_draft() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = project(root.path())?;
    let editor = &mut app.editor;
    let id = editor.assets.create_script("locked")?;
    editor.script_editor.open(&editor.assets, id)?;
    let doc = &mut editor.script_editor.documents[0];
    let path = doc.path.clone();
    let original = fs::read(&path)?;
    let permissions = fs::metadata(&path)?.permissions();
    let mut locked = permissions.clone();
    locked.set_readonly(true);
    doc.text = "return 2".into();
    fs::set_permissions(&path, locked)?;
    let result = editor.save_all_documents();
    fs::set_permissions(&path, permissions)?;
    let error = format!("{:#}", result.unwrap_err());
    assert_eq!(fs::read(&path)?, original);
    assert!(editor.script_editor.is_dirty());
    assert!(
        error.contains("read-only") && error.contains(&path.display().to_string()),
        "{error}"
    );
    assert_eq!(editor.save_all_documents()?, SaveOutcome::Saved);
    assert_eq!(fs::read_to_string(path)?, "return 2");
    assert!(editor.script_editor.documents[0].save_error.is_none());
    Ok(())
}

#[cfg(all(windows, feature = "wasm"))]
#[test]
fn rust_blocked_replace_keeps_the_draft_and_checks_disk_again_on_retry() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir()?;
    let src = root.path().join("source/rust/motion/src");
    fs::create_dir_all(&src)?;
    let path = src.join("lib.rs");
    fs::write(&path, "mod helper;")?;
    let sibling = src.join("helper.rs");
    fs::write(&sibling, "pub fn helper() {}")?;
    let mut app = project(root.path())?;
    let editor = &mut app.editor;
    let asset = AssetId::parse("plugin/motion")?;
    let dock = &mut editor.script_editor;
    dock.open_file(&editor.assets, asset.clone())?;
    dock.open_source(&editor.assets, asset, Some("helper.rs".into()))?;
    let draft = "mod helper;\nfn entry() {}";
    dock.documents[0].text = draft.to_owned();
    dock.documents[1].text.push_str("\nfn accepted() {}");
    let generation = editor.assets.script_revision().1;
    editor.apply_edit(zeph_render::editing::EditCommand::SetProjectTitle {
        title: "Pending change".into(),
    })?;
    let manifest = root.path().join("project.json");
    let before = fs::read(&manifest)?;
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)?;
    let error = format!("{:#}", editor.save_all_documents().unwrap_err());
    let docs = &editor.script_editor.documents;
    assert_eq!(fs::read_to_string(&path)?, "mod helper;");
    assert!(editor.session.is_dirty());
    assert_eq!(fs::read(&manifest)?, before);
    assert_eq!(docs[0].text, draft);
    assert!(docs[0].is_dirty());
    assert!(!docs[1].is_dirty());
    assert_eq!(fs::read_to_string(&sibling)?, docs[1].text);
    assert_eq!(editor.assets.script_revision().1, generation + 1);
    assert_eq!(fs::read_dir(&src)?.count(), 2);
    let diagnostic = docs[0].save_error.as_deref().unwrap();
    assert!(error.contains(diagnostic), "{error}");
    assert!(
        diagnostic.contains(&path.canonicalize()?.display().to_string()),
        "{error}"
    );
    assert!(
        diagnostic.contains("replace") && diagnostic.contains("save again"),
        "{error}"
    );
    assert_eq!(diagnostic.matches("os error").count(), 1);
    drop(reader);
    let exclusive = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)?;
    let locked = format!("{:#}", editor.save_all_documents().unwrap_err());
    drop(exclusive);
    assert!(
        locked.contains("lib.rs") && locked.contains("save again"),
        "{locked}"
    );
    assert_eq!(editor.script_editor.documents[0].text, draft);
    assert_eq!(fs::read(&manifest)?, before);
    fs::write(&path, "mod helper; // external")?;
    let conflict = format!("{:#}", editor.save_all_documents().unwrap_err());
    assert!(
        conflict.contains("changed on disk") && conflict.contains("lib.rs"),
        "{conflict}"
    );
    assert_eq!(fs::read_to_string(&path)?, "mod helper; // external");
    assert_eq!(editor.script_editor.documents[0].text, draft);
    fs::write(&path, "mod helper;")?;
    assert_eq!(editor.save_all_documents()?, SaveOutcome::Saved);
    assert_eq!(editor.save_all_documents()?, SaveOutcome::Unchanged);
    assert_eq!(editor.assets.script_revision().1, generation + 2);
    assert_eq!(
        Document::load(&manifest)?.1.project().title,
        "Pending change"
    );
    assert!(editor.script_editor.documents[0].save_error.is_none());
    assert_eq!(fs::read_to_string(&path)?, draft);
    assert!(!editor.script_editor.is_dirty());
    Ok(())
}
