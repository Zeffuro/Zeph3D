use super::*;

#[test]
fn recovery_chooser_names_same_age_manual_drafts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let store = Store::new(state.path(), &document);
    let now = SystemTime::now();
    for (title, age) in [("Alpha", 30), ("Beta", 20), ("Beta", 10)] {
        let (_, mut draft) = Document::load(&manifest)?;
        draft.execute(EditCommand::SetProjectTitle {
            title: title.into(),
        })?;
        let snapshot = Snapshot::from_session(&document, &draft)?;
        store.write_retained(&snapshot, None)?;
        let entry = store.available()?.entries.remove(0);
        fs::OpenOptions::new()
            .write(true)
            .open(&entry.path)?
            .set_modified(now - Duration::from_secs(age))?;
    }
    let draft_hashes: Vec<_> = store
        .available()?
        .entries
        .into_iter()
        .map(|entry| (entry.path, entry.fingerprint))
        .collect();

    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let output = ctx.run_ui(
        egui::RawInput {
            focused: true,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(520.0, 420.0),
            )),
            ..Default::default()
        },
        |ui| {
            assert!(editor.show_recovery(ui.ctx()));
        },
    );
    let nodes = output
        .platform_output
        .accesskit_update
        .context("Recovery accessibility tree")?
        .nodes;
    for label in [
        "Manual draft 1 (Beta, ",
        "Manual draft 2 (Beta, ",
        "Manual draft 3 (Alpha, ",
    ] {
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.label().is_some_and(|text| text.starts_with(label))),
            "Missing named recovery option {label}"
        );
    }
    assert!(!editor.session.is_dirty());
    for (path, fingerprint) in draft_hashes {
        assert_eq!(fingerprint, Some(blake3::hash(&fs::read(path)?)));
    }
    assert_eq!(fs::read(&manifest)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_usage_includes_other_projects_without_offering_their_drafts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let labels = |editor: &mut Editor| {
        editor.load_recovery(Some(state.path()));
        editor.open_recovery();
        ctx.run_ui(Default::default(), |ui| {
            assert!(editor.show_recovery(ui.ctx()));
        })
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .filter_map(|(_, node)| node.value().map(str::to_owned))
        .collect::<Vec<_>>()
    };
    let write = |path: &std::path::Path| -> Result<u64> {
        let (doc, mut draft) = Document::load(path)?;
        draft.execute(EditCommand::SetProjectTitle {
            title: "Revised".into(),
        })?;
        let store = Store::new(state.path(), &doc);
        let copy = store.write(&Snapshot::from_session(&doc, &draft)?, None)?;
        Ok(fs::metadata(copy.path())?.len())
    };
    let other = root.path().join("other.json");
    fs::write(&other, PROJECT)?;
    let bytes = write(&other)?;
    let first = labels(&mut editor);
    assert!(first.contains(&chooser::usage_label(1, bytes)), "{first:?}");
    assert!(
        first
            .iter()
            .any(|label| label.starts_with("No recovery copy"))
    );
    let total = bytes + write(&manifest)?;
    let both = labels(&mut editor);
    assert!(both.contains(&chooser::usage_label(2, total)), "{both:?}");
    assert_eq!(editor.recovery.available.len(), 1);
    Ok(())
}

#[test]
fn recovery_comparison_offers_a_jump_only_for_different_content() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.load_recovery(Some(state.path()));
    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "First title".into(),
    })?;
    editor.write_recovery_draft()?;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    for different in [false, true] {
        if different {
            editor.apply_edit(EditCommand::SetProjectTitle {
                title: "Other title".into(),
            })?;
        }
        editor.open_recovery();
        editor.apply_recovery_choice(Choice::Compare)?;
        let nodes = ctx
            .run_ui(Default::default(), |ui| {
                assert!(editor.show_recovery(ui.ctx()));
            })
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes;
        assert_eq!(
            nodes
                .iter()
                .any(|(_, node)| node.value() == Some("Same content")),
            !different
        );
        assert_eq!(
            nodes
                .iter()
                .any(|(_, node)| node.label() == Some("First difference")),
            different
        );
        assert_eq!(
            editor.session.project().title,
            if different {
                "Other title"
            } else {
                "First title"
            }
        );
        assert_eq!(fs::read(&manifest)?, PROJECT);
    }
    Ok(())
}

#[test]
fn recovery_storage_reports_small_and_large_sizes() {
    for (count, bytes, expected) in [
        (0, 0, "0 files, 0 B"),
        (1, 832, "1 file, 832 B"),
        (2, 1024, "2 files, 1.0 KiB"),
        (3, 1536, "3 files, 1.5 KiB"),
        (12, 24 * 1024 * 1024, "12 files, 24.0 MiB"),
    ] {
        assert_eq!(
            chooser::usage_label(count, bytes),
            format!("{expected} across all projects")
        );
    }
}
