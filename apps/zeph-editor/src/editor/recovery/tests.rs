use std::fs;

use zeph_render::editing::EditCommand;

use super::*;
use crate::editor::Document;

const PROJECT: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"level",
    "scenes":[{"id":"level","title":"Level","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]
}"#;

#[test]
fn recovery_ticks_without_drawing_the_workbench() -> Result<()> {
    use eframe::App as _;

    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    let mut app =
        crate::editor::EditorApp::from_editor(editor, root.path(), Some(state.path().to_owned()));
    app.editor.apply_edit(EditCommand::SetProjectTitle {
        title: "Unsaved title".into(),
    })?;

    let context = egui::Context::default();
    let tick = |app: &mut crate::editor::EditorApp| {
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .minimized = Some(true);
        let _ = context.run_ui(input, |ui| {
            app.logic(ui.ctx(), &mut eframe::Frame::_new_kittest());
        });
    };
    tick(&mut app);
    assert!(app.editor.recovery.due.is_some());
    assert!(app.editor.recovery.owned.is_none());
    app.editor.recovery.due = Some(Instant::now());
    app.editor.session.begin_transaction()?;
    tick(&mut app);
    assert!(app.editor.recovery.owned.is_none());
    app.editor.session.cancel_transaction()?;
    tick(&mut app);

    let recovery = &app.editor.recovery;
    let stored = recovery
        .store
        .as_ref()
        .unwrap()
        .read(recovery.owned.as_ref().expect("timed recovery copy").path())?;
    assert_eq!(stored.manifest["title"], "Unsaved title");
    assert_eq!(fs::read(&manifest)?, PROJECT);
    Ok(())
}

#[test]
#[cfg(windows)]
fn recovery_writes_and_reopens_a_copy_under_a_long_windows_path() -> Result<()> {
    use std::os::windows::ffi::OsStrExt;

    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, mut session) = Document::load(&manifest)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Unsaved title".into(),
    })?;
    let state = root
        .path()
        .join("state".repeat(18))
        .join("recovery".repeat(12));
    let store = Store::new(&state, &document);
    let snapshot = Snapshot::from_session(&document, &session)?;
    let copy = store.write(&snapshot, None)?;
    let path = copy.path().to_owned();
    assert!(path.as_os_str().encode_wide().count() > 260);
    assert!(path.starts_with(&state));
    drop(copy);
    assert_eq!(store.available()?.entries.len(), 1);
    assert_eq!(store.read(&path)?.manifest["title"], "Unsaved title");
    assert_eq!(fs::read(&manifest)?, PROJECT);
    let (_, fingerprint) = store.read_for_restore(&path)?;
    assert!(store.remove_if_unchanged(&path, fingerprint)?);
    assert!(store.available()?.entries.is_empty());
    Ok(())
}

#[test]
fn recovery_survives_reopen_without_writing_or_replacing_changed_source() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, mut edits) = Document::load(&manifest)?;
    edits.execute(EditCommand::SetProjectTitle {
        title: "Recovered title".into(),
    })?;
    let snapshot = Snapshot::from_session(&document, &edits)?;
    assert!(snapshot.base_modified.is_some());
    let store = Store::new(state.path(), &document);
    let saved = store.write(&snapshot, None)?.path().to_owned();
    assert!(saved.starts_with(state.path()));
    assert_eq!(fs::read(&manifest)?, PROJECT);
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    assert!(editor.recovery.visible);
    editor.apply_recovery_choice(Choice::Keep)?;
    assert!(saved.is_file());
    assert!(!editor.session.is_dirty());
    editor.open_recovery();

    let mut external: serde_json::Value = serde_json::from_slice(PROJECT)?;
    external["title"] = "External title".into();
    let external = serde_json::to_vec(&external)?;
    fs::write(&manifest, &external)?;
    assert!(editor.apply_recovery_choice(Choice::Restore).is_err());
    assert_eq!(fs::read(&manifest)?, external);
    assert!(saved.is_file());

    fs::write(&manifest, PROJECT)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(state.path().join("recovery-v1/store.lock"))?;
    lock.try_lock()?;
    assert!(editor.apply_recovery_choice(Choice::Restore).is_err());
    assert!(!editor.session.is_dirty());
    assert_eq!(store.usage()?.0, 1);
    drop(lock);
    editor.apply_recovery_choice(Choice::Restore)?;
    assert_eq!(editor.session.project().title, "Recovered title");
    assert!(editor.session.is_dirty());
    assert_eq!(fs::read(&manifest)?, PROJECT);
    assert!(saved.is_file());
    editor.save_project()?;
    assert!(!saved.exists());
    assert_eq!(store.usage()?.0, 0);
    assert_eq!(
        Document::load(&manifest)?.1.project().title,
        "Recovered title"
    );
    Ok(())
}

#[test]
fn recovery_can_select_an_older_matching_copy_without_discarding_the_latest() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, mut session) = Document::load(&manifest)?;
    let store = Store::new(state.path(), &document);
    session.execute(EditCommand::SetProjectTitle {
        title: "Earlier draft".into(),
    })?;
    let snapshot = Snapshot::from_session(&document, &session)?;
    let earlier = store.write(&snapshot, None)?.path().to_owned();
    let active = (0..MAX_FILES - 2)
        .map(|_| store.write(&snapshot, None))
        .collect::<Result<Vec<_>>>()?;

    let foreign = std::str::from_utf8(PROJECT)?.replace("\"Project\"", "\"Other base\"");
    fs::write(&manifest, foreign)?;
    let (document, mut session) = Document::load(&manifest)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Newer draft".into(),
    })?;
    let newer = store
        .write(&Snapshot::from_session(&document, &session)?, None)?
        .path()
        .to_owned();

    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    assert_eq!(editor.recovery.choice.as_deref(), Some(newer.as_path()));
    assert!(editor.apply_recovery_choice(Choice::Restore).is_err());
    editor.apply_recovery_choice(Choice::Keep)?;
    editor.open_recovery();
    assert_eq!(editor.recovery.available.len(), 2);
    editor.apply_recovery_choice(Choice::Select(earlier.clone()))?;
    assert!(editor.recovery.visible);
    editor.apply_recovery_choice(Choice::Compare)?;
    assert!(editor.recovery.compare);
    editor.apply_recovery_choice(Choice::Restore)?;
    assert_eq!(editor.session.project().title, "Earlier draft");
    assert_eq!(editor.recovery.owned.as_ref().unwrap().path(), earlier);
    assert_eq!(store.usage()?.0, MAX_FILES);
    assert_eq!(fs::read(&manifest)?, PROJECT);
    assert!(newer.is_file());

    editor.save_project()?;
    assert_eq!(
        Document::load(&manifest)?.1.project().title,
        "Earlier draft"
    );
    assert!(!earlier.exists());
    assert_eq!(store.available()?.entries.len(), 1);
    assert_eq!(store.read(&newer)?.manifest["title"], "Newer draft");
    assert!(active.iter().all(|copy| copy.path().is_file()));
    Ok(())
}

#[test]
fn recovery_lists_a_healthy_copy_even_if_another_lock_cannot_open() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, mut session) = Document::load(&manifest)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Draft".into(),
    })?;
    let store = Store::new(state.path(), &document);
    let damaged = store
        .write(&Snapshot::from_session(&document, &session)?, None)?
        .path()
        .to_owned();
    let healthy = store
        .write(&Snapshot::from_session(&document, &session)?, None)?
        .path()
        .to_owned();
    let obstructed = damaged.with_extension("lock");
    fs::remove_file(&obstructed)?;
    fs::create_dir(&obstructed)?;
    let available = store.available()?;
    assert_eq!(available.entries.len(), 1);
    assert_eq!(available.entries[0].path, healthy);
    assert!(available.error.is_some());
    assert!(damaged.is_file() && obstructed.is_dir());
    Ok(())
}

#[test]
fn recovery_timer_records_failed_writes_and_retry_keeps_snapshot_outside_project() -> Result<()> {
    for newer_error in [None, Some("A separate editor error")] {
        let root = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let manifest = root.path().join("project.json");
        fs::write(&manifest, PROJECT)?;
        let obstruction = state.path().join("recovery-v1");
        fs::write(&obstruction, b"blocked")?;
        let (document, session) = Document::load(&manifest)?;
        let mut editor = Editor::from_session(session, root.path(), None);
        editor.document = Some(document);
        editor.load_recovery(Some(state.path()));
        editor.apply_edit(EditCommand::SetProjectTitle {
            title: "Unsaved title".into(),
        })?;
        let ctx = egui::Context::default();
        editor.recovery.due = Some(Instant::now());
        editor.update_recovery(&ctx);
        assert!(
            editor
                .recovery
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with(WRITE_ERROR_PREFIX))
        );
        assert_eq!(editor.error, editor.recovery.error);
        if let Some(error) = newer_error {
            editor.error = Some(error.into());
        }
        assert_eq!(fs::read(&obstruction)?, b"blocked");
        fs::remove_file(obstruction)?;
        editor.recovery.due = Some(Instant::now());
        editor.update_recovery(&ctx);
        assert!(editor.recovery.error.is_none());
        assert_eq!(editor.error.as_deref(), newer_error);
        assert!(
            editor
                .recovery
                .owned
                .as_ref()
                .unwrap()
                .path()
                .starts_with(state.path())
        );
        assert!(editor.session.is_dirty());
        assert_eq!(fs::read(&manifest)?, PROJECT);
    }
    Ok(())
}

#[test]
fn recovery_restored_by_two_sessions_survives_the_first_session_discarding() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, mut session) = Document::load(&manifest)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Recovered title".into(),
    })?;
    let store = Store::new(state.path(), &document);
    let saved = store
        .write(&Snapshot::from_session(&document, &session)?, None)?
        .path()
        .to_owned();
    let open = || -> Result<Box<Editor>> {
        let (document, session) = Document::load(&manifest)?;
        let mut editor = Box::new(Editor::from_session(session, root.path(), None));
        editor.document = Some(document);
        editor.load_recovery(Some(state.path()));
        Ok(editor)
    };
    let mut first = open()?;
    let mut second = open()?;
    assert_eq!(first.recovery.choice.as_deref(), Some(saved.as_path()));
    assert_eq!(second.recovery.choice.as_deref(), Some(saved.as_path()));
    first.apply_recovery_choice(Choice::Restore)?;
    second.apply_recovery_choice(Choice::Restore)?;
    let owned = |editor: &Editor| {
        editor
            .recovery
            .owned
            .as_ref()
            .map(|copy| copy.path().to_owned())
            .unwrap()
    };
    assert_ne!(owned(&first), owned(&second));
    first.open_recovery();
    assert_eq!(
        first.recovery.choice.as_deref(),
        Some(owned(&first).as_path())
    );
    let second_path = owned(&second);
    let (_, fingerprint) = store.read_for_restore(&second_path)?;
    assert!(!store.remove_if_unchanged(&second_path, fingerprint)?);
    first.apply_recovery_choice(Choice::Discard)?;

    assert_eq!(
        store.read(&owned(&second))?.manifest["title"],
        "Recovered title"
    );
    assert!(second.session.is_dirty());
    assert_eq!(fs::read(&manifest)?, PROJECT);
    assert!(open()?.recovery.choice.is_none());
    drop(second);
    let mut reopened = open()?;
    reopened.apply_recovery_choice(Choice::Restore)?;
    assert_eq!(reopened.session.project().title, "Recovered title");
    Ok(())
}

#[test]
fn recovery_keeps_the_reused_original_when_the_other_session_discards() -> Result<()> {
    for keep_second_live in [false, true] {
        let root = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        for index in 0..MAX_FILES - 2 {
            let path = root.path().join(format!("other-{index}.json"));
            fs::write(&path, PROJECT)?;
            let (document, mut session) = Document::load(&path)?;
            session.execute(EditCommand::SetProjectTitle {
                title: format!("Unrelated draft {index}"),
            })?;
            Store::new(state.path(), &document)
                .write(&Snapshot::from_session(&document, &session)?, None)?;
        }

        let manifest = root.path().join("project.json");
        fs::write(&manifest, PROJECT)?;
        let (document, mut session) = Document::load(&manifest)?;
        session.execute(EditCommand::SetProjectTitle {
            title: "First draft".into(),
        })?;
        let store = Store::new(state.path(), &document);
        let original = store
            .write(&Snapshot::from_session(&document, &session)?, None)?
            .path()
            .to_owned();
        assert_eq!(store.usage()?.0, MAX_FILES - 1);

        let open = || -> Result<Box<Editor>> {
            let (document, session) = Document::load(&manifest)?;
            let mut editor = Box::new(Editor::from_session(session, root.path(), None));
            editor.document = Some(document);
            editor.load_recovery(Some(state.path()));
            Ok(editor)
        };
        let mut first = open()?;
        first.apply_recovery_choice(Choice::Restore)?;
        let first_copy = first.recovery.owned.as_ref().unwrap().path().to_owned();
        assert_ne!(first_copy, original);
        assert_eq!(store.usage()?.0, MAX_FILES);

        let mut second = open()?;
        second.apply_recovery_choice(Choice::Restore)?;
        assert_eq!(second.recovery.owned.as_ref().unwrap().path(), original);
        second.apply_edit(EditCommand::SetProjectTitle {
            title: "Second session draft".into(),
        })?;
        second.recovery.due = Some(Instant::now());
        second.update_recovery(&egui::Context::default());
        assert_eq!(
            store.read(&original)?.manifest["title"],
            "Second session draft"
        );
        let second = keep_second_live.then_some(second);

        first.open_recovery();
        first.apply_recovery_choice(Choice::Discard)?;
        assert!(!first_copy.exists());
        assert_eq!(
            store.read(&original)?.manifest["title"],
            "Second session draft"
        );
        assert_eq!(store.usage()?.0, MAX_FILES - 1);
        assert_eq!(fs::read(&manifest)?, PROJECT);
        drop(second);
    }
    Ok(())
}

#[test]
fn recovery_chooser_keeps_a_replaced_copy_until_it_is_reopened() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, mut session) = Document::load(&manifest)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "First draft".into(),
    })?;
    let store = Store::new(state.path(), &document);
    let path = store
        .write(&Snapshot::from_session(&document, &session)?, None)?
        .path()
        .to_owned();
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    assert_eq!(editor.recovery.choice.as_deref(), Some(path.as_path()));

    let mut replacement = store.read(&path)?;
    replacement.manifest["title"] = "Newer draft".into();
    fs::write(&path, serde_json::to_vec(&replacement)?)?;
    for action in [Choice::Restore, Choice::Discard] {
        let error = editor.apply_recovery_choice(action).unwrap_err();
        assert!(error.to_string().contains("The recovery copy changed"));
        editor.recovery.error = Some(error.to_string());
        assert_eq!(store.read(&path)?.manifest["title"], "Newer draft");
        assert!(!editor.session.is_dirty());
    }
    editor.open_recovery();
    assert!(editor.recovery.error.is_none());
    editor.apply_recovery_choice(Choice::Discard)?;
    assert!(!path.exists());
    assert_eq!(fs::read(&manifest)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_retention_respects_both_count_and_size() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, mut session) = Document::load(&manifest)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Draft".into(),
    })?;
    let mut snapshot = Snapshot::from_session(&document, &session)?;
    let store = Store::new(state.path(), &document);
    for _ in 0..MAX_FILES + 2 {
        let new = store.write(&snapshot, None)?;
        assert!(new.path().is_file());
    }
    assert_eq!(store.usage()?.0, MAX_FILES);
    snapshot.manifest["payload"] = serde_json::Value::String("x".repeat(4_000_000));
    for _ in 0..7 {
        let new = store.write(&snapshot, None)?;
        assert!(new.path().is_file());
    }
    let (count, bytes) = store.usage()?;
    assert!(count < MAX_FILES && bytes <= MAX_STORAGE);
    snapshot.manifest.as_object_mut().unwrap().remove("payload");
    let live: Vec<_> = (0..MAX_FILES)
        .map(|_| store.write(&snapshot, None))
        .collect::<Result<_>>()?;
    assert!(store.write(&snapshot, None).is_err());
    assert_eq!(store.usage()?.0, MAX_FILES);
    assert!(live.iter().all(|copy| copy.path().is_file()));
    assert!(store.available()?.entries.is_empty());
    assert_eq!(fs::read(&manifest)?, PROJECT);
    Ok(())
}
