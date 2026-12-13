use super::*;

#[test]
fn pending_timer_cannot_publish_after_save_undo_or_manual_checkpoint() -> Result<()> {
    use crate::editor::actions::{SAVE, UNDO, WRITE_DRAFT};

    for action in [SAVE, UNDO, WRITE_DRAFT] {
        let root = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let manifest = root.path().join("project.json");
        fs::write(&manifest, PROJECT)?;
        let (document, session) = Document::load(&manifest)?;
        let store = Store::new(state.path(), &document);
        let mut editor = Editor::from_session(session, root.path(), None);
        editor.document = Some(document);
        editor.load_recovery(Some(state.path()));
        editor.apply_edit(EditCommand::SetProjectTitle {
            title: "Timed edit".into(),
        })?;

        let ctx = egui::Context::default();
        editor.recovery.due = Some(Instant::now());
        editor.update_recovery(&ctx);
        let pending = editor
            .recovery
            .pending
            .as_mut()
            .context("Timer did not start")?;
        let result = pending.receiver.recv_timeout(Duration::from_secs(5))??;
        let (sender, receiver) = mpsc::sync_channel(1);
        pending.receiver = receiver;
        assert_eq!(store.usage()?.0, 0);

        if action == WRITE_DRAFT {
            editor.apply_edit(EditCommand::SetProjectTitle {
                title: "Manual checkpoint".into(),
            })?;
            let obstruction = state.path().join("recovery-v1");
            fs::write(&obstruction, b"blocked")?;
            assert!(editor.invoke_action(WRITE_DRAFT, None).is_err());
            assert!(editor.recovery.pending.is_some());
            fs::remove_file(obstruction)?;
        }
        editor.invoke_action(action, None)?;
        editor.update_recovery(&ctx);
        assert!(sender.send(Ok(result)).is_err());
        assert!(editor.recovery.pending.is_none());
        assert!(editor.recovery.owned.is_none());
        let copies = store.available()?.entries;
        if action == WRITE_DRAFT {
            assert_eq!(copies.len(), 1);
            assert!(copies[0].manual);
            assert_eq!(
                store.read(&copies[0].path)?.manifest["title"],
                "Manual checkpoint"
            );
        } else {
            assert!(copies.is_empty());
            assert!(!editor.session.is_dirty());
        }
    }
    Ok(())
}

#[test]
fn timed_recovery_keeps_captured_revision_and_follows_later_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let store = Store::new(state.path(), &document);
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "First edit".into(),
    })?;
    let revision = editor.session.revision();
    let ctx = egui::Context::default();
    editor.recovery.due = Some(Instant::now());
    editor.update_recovery(&ctx);
    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "Later edit".into(),
    })?;
    run_timer(&mut editor, &ctx)?;
    assert_eq!(editor.recovery.revision, Some(revision));
    let path = editor.recovery.owned.as_ref().unwrap().path().to_owned();
    assert_eq!(store.read(&path)?.manifest["title"], "First edit");
    editor.recovery.due = Some(Instant::now());
    run_timer(&mut editor, &ctx)?;
    assert_eq!(editor.recovery.revision, Some(editor.session.revision()));
    assert_eq!(editor.recovery.owned.as_ref().unwrap().path(), path);
    assert_eq!(store.read(&path)?.manifest["title"], "Later edit");

    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "Undone edit".into(),
    })?;
    editor.recovery.due = Some(Instant::now());
    editor.update_recovery(&ctx);
    let pending = editor
        .recovery
        .pending
        .as_mut()
        .context("Timer did not start")?;
    wait_for_preparation(pending)?;
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(editor.recovery.pending.is_none());
    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "Different edit".into(),
    })?;
    editor.update_recovery(&ctx);
    assert_eq!(store.read(&path)?.manifest["title"], "Later edit");
    editor.recovery.due = Some(Instant::now());
    run_timer(&mut editor, &ctx)?;
    assert_eq!(store.read(&path)?.manifest["title"], "Different edit");
    assert_eq!(fs::read(&manifest)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_discard_only_removes_the_selected_divergent_copy() -> Result<()> {
    for compare in [false, true] {
        let root = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let manifest = root.path().join("project.json");
        fs::write(&manifest, PROJECT)?;
        let (document, mut session) = Document::load(&manifest)?;
        session.execute(EditCommand::SetProjectTitle {
            title: "Original draft".into(),
        })?;
        let store = Store::new(state.path(), &document);
        let original = store
            .write(&Snapshot::from_session(&document, &session)?, None)?
            .path()
            .to_owned();
        let bytes = fs::read(&original)?;
        let open = || -> Result<Box<Editor>> {
            let (document, session) = Document::load(&manifest)?;
            let mut editor = Box::new(Editor::from_session(session, root.path(), None));
            editor.document = Some(document);
            editor.load_recovery(Some(state.path()));
            Ok(editor)
        };
        let mut editor = open()?;
        editor.apply_recovery_choice(Choice::Restore)?;
        let current = editor.recovery.owned.as_ref().unwrap().path().to_owned();
        assert_ne!(original, current);
        assert_eq!(fs::read(&current)?, bytes);
        editor.apply_edit(EditCommand::SetProjectTitle {
            title: "Edited after restore".into(),
        })?;
        editor.recovery.due = Some(Instant::now());
        run_timer(&mut editor, &egui::Context::default())?;
        assert_eq!(
            store.read(&current)?.manifest["title"],
            "Edited after restore"
        );
        editor.open_recovery();
        assert_eq!(editor.recovery.choice.as_deref(), Some(current.as_path()));
        assert_eq!(editor.recovery.available[0].path, original);
        if compare {
            editor.apply_recovery_choice(Choice::Compare)?;
        }
        editor.apply_recovery_choice(Choice::Discard(store.fingerprint(&current)?))?;
        assert!(!current.exists());
        assert!(original.exists(), "Discard removed the unselected original");
        assert_eq!(fs::read(&original)?, bytes);
        assert!(editor.session.is_dirty());
        assert_eq!(editor.session.project().title, "Edited after restore");
        drop(editor);
        let mut reopened = open()?;
        reopened.apply_recovery_choice(Choice::Restore)?;
        assert_eq!(reopened.session.project().title, "Original draft");
        assert_eq!(fs::read(&manifest)?, PROJECT);
    }
    Ok(())
}

#[test]
fn recovery_discard_queued_before_a_timed_replacement_cannot_delete_it() -> Result<()> {
    use egui::accesskit::{Action, ActionRequest, TreeId};

    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let store = Store::new(state.path(), &document);
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let publish = |editor: &mut Editor, title: &str| -> Result<()> {
        editor.apply_edit(EditCommand::SetProjectTitle {
            title: title.into(),
        })?;
        editor.recovery.due = Some(Instant::now());
        run_timer(editor, &ctx)
    };
    let draw = |editor: &mut Editor, events| {
        let output = ctx.run_ui(
            egui::RawInput {
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                editor.show_recovery(ui.ctx());
            },
        );
        output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some("Discard"))
            .unwrap()
            .0
    };
    let discard = |target_node| {
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        })]
    };
    publish(&mut editor, "First draft")?;
    editor.open_recovery();
    let path = editor.recovery.choice.clone().unwrap();
    draw(&mut editor, vec![]);
    let old = draw(&mut editor, vec![]);
    publish(&mut editor, "Replacement")?;
    assert_eq!(editor.recovery.choice.as_deref(), Some(path.as_path()));
    let current = draw(&mut editor, discard(old));
    assert!(path.exists(), "Queued Discard removed the replacement");
    assert_eq!(store.read(&path)?.manifest["title"], "Replacement");
    let mut rewritten = store.read(&path)?;
    rewritten.manifest["title"] = "Rewritten without changing the timestamp".into();
    fs::write(&path, serde_json::to_vec(&rewritten)?)?;
    let latest = draw(&mut editor, discard(current));
    assert!(path.exists(), "Queued Discard removed the rewritten copy");
    draw(&mut editor, discard(latest));
    assert!(!path.exists());
    assert_eq!(fs::read(manifest)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_comparison_cannot_discard_a_same_path_timer_replacement() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let store = Store::new(state.path(), &document);
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    let ctx = egui::Context::default();
    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "First draft".into(),
    })?;
    editor.recovery.due = Some(Instant::now());
    run_timer(&mut editor, &ctx)?;
    let path = editor.recovery.owned.as_ref().unwrap().path().to_owned();

    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "Updated draft".into(),
    })?;
    editor.open_recovery();
    editor.apply_recovery_choice(Choice::Compare)?;
    assert_eq!(
        editor.recovery.compare.as_ref().unwrap().snapshot.manifest["title"],
        "First draft"
    );
    editor.recovery.due = Some(Instant::now());
    run_timer(&mut editor, &ctx)?;

    assert_eq!(editor.recovery.owned.as_ref().unwrap().path(), path);
    assert!(editor.recovery.compared_copy_changed());
    let shown = editor.recovery.compare.as_ref().unwrap().fingerprint;
    assert!(
        editor
            .apply_recovery_choice(Choice::Discard(shown))
            .is_err()
    );
    assert_eq!(store.read(&path)?.manifest["title"], "Updated draft");
    assert_eq!(fs::read(manifest)?, PROJECT);

    editor.apply_recovery_choice(Choice::Compare)?;
    editor.apply_recovery_choice(Choice::Compare)?;
    assert_eq!(
        editor.recovery.compare.as_ref().unwrap().snapshot.manifest["title"],
        "Updated draft"
    );
    Ok(())
}
