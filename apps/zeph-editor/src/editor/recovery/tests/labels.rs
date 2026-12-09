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
