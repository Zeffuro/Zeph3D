use zeph_render::{GameplayNumber, GameplayValue, editing::EditCommand};

use super::*;

const PROJECT: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"level",
    "scenes":[{"id":"level","title":"Level","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]
}"#;

fn draft(root: &Path, project: &str) -> Result<(Store, PathBuf, Snapshot<Box<RawValue>>)> {
    let project_directory = root.join(project);
    fs::create_dir(&project_directory)?;
    let source = project_directory.join("project.json");
    fs::write(&source, PROJECT)?;
    let (document, mut session) = Document::load(&source)?;
    session.execute(EditCommand::SetProjectTitle {
        title: format!("Draft {project}"),
    })?;
    Ok((
        Store::new(&root.join("state"), &document),
        source,
        Snapshot::from_session(&document, &session)?,
    ))
}

fn abandon_stage(store: &Store, _lock: &StoreLock, bytes: &[u8]) -> Result<PathBuf> {
    let mut stage = create_stage(&store.directory.canonicalize()?)?;
    stage.write_all(bytes)?;
    stage.as_file().sync_all()?;
    let (file, path) = stage.keep()?;
    drop(file);
    Ok(path)
}

#[test]
fn recovery_store_restores_large_project_whose_compact_snapshot_fits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project_directory = root.path().join("project");
    fs::create_dir(&project_directory)?;
    let source = project_directory.join("project.json");
    let mut project: serde_json::Value = serde_json::from_slice(PROJECT)?;
    project["scenes"][0]["geometry"]["entities"] = serde_json::Value::Array(
        (0..10_000)
            .map(|index| {
                serde_json::json!({
                    "id": format!("group-{index}"),
                    "name": format!("Group {index} for the moving platform in the lower workshop area"),
                })
            })
            .collect(),
    );
    let base = serde_json::to_vec(&project)?;
    fs::write(&source, &base)?;
    let modified = fs::metadata(&source)?.modified()?;
    let (document, mut session) = Document::load(&source)?;
    session.execute(EditCommand::RenameEntity {
        scene: "level".into(),
        entity: "group-9999".into(),
        name: "Recovered platform group".into(),
    })?;
    assert!(session.manifest_json()?.len() as u64 > MAX_SNAPSHOT);

    let store = Store::new(&root.path().join("state"), &document);
    let snapshot = Snapshot::from_session(&document, &session)?;
    let copy = store.write(&snapshot, None)?;
    assert!(fs::metadata(copy.path())?.len() < MAX_SNAPSHOT);
    let draft = store.read(copy.path())?;
    let (base_document, mut restored) = Document::load(&source)?;
    assert!(draft.matches_source(&base_document));
    let manifest = serde_json::to_vec(&draft.manifest)?;
    restored.restore_manifest(&project_directory, manifest.as_slice())?;
    let scene = restored.project().scenes[0]
        .entities()
        .context("entity scene")?;
    assert!(restored.is_dirty());
    assert_eq!(scene.entities.len(), 10_000);
    assert_eq!(scene.entities[9_999].id, "group-9999");
    assert_eq!(scene.entities[9_999].name, "Recovered platform group");
    assert_eq!(fs::read(&source)?, base);
    assert_eq!(fs::metadata(source)?.modified()?, modified);
    Ok(())
}

#[test]
fn recovery_store_embeds_compact_manifest_in_a_version_one_envelope() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("project.json");
    let authored = br#"{
        "version":1,"title":"Project","default_scene":"level",
        "game_variables":{"fraction":1.2345678901234567},
        "scenes":[{"id":"level","title":"Level","background":[-0.0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"group","name":"Group",
                "components":[{"type":"zeph/animation-state-machine","version":9,"required":false,
                    "fields":{"large":18446744073709551615}}]}]}}]
    }"#;
    fs::write(&source, authored)?;
    let (document, mut session) = Document::load(&source)?;
    let title = "Draft \"lift\" \\ snow 雪\nnext line";
    session.execute(EditCommand::SetProjectTitle {
        title: title.into(),
    })?;
    let compact = serde_json::to_vec(session.project())?;
    let store = Store::new(&root.path().join("state"), &document);
    let raw = Snapshot::from_session(&document, &session)?;
    let new_copy = store.write(&raw, None)?;
    let new_bytes = fs::read(new_copy.path())?;
    let written: Snapshot<Box<RawValue>> = serde_json::from_slice(&new_bytes)?;
    assert_eq!(written.version, 1);
    assert_eq!(written.manifest.get().as_bytes(), compact);

    let old = Snapshot::from_bytes(&new_bytes)?;
    let old_copy = store.write_retained(&old, None)?;
    let direct = EditSession::read_manifest(compact.as_slice())?;
    assert_eq!(
        direct.inspect_scene("level")?.background()[0].to_bits(),
        (-0.0_f32).to_bits()
    );

    // Both restore paths decode the manifest through the version-one JSON value reader.
    let new_manifest: serde_json::Value = serde_json::from_slice(&compact)?;
    let old_manifest: serde_json::Value =
        serde_json::from_slice(&serde_json::to_vec(&old.manifest)?)?;
    for (path, expected) in [
        (new_copy.path(), new_manifest),
        (&old_copy.path, old_manifest),
    ] {
        let draft = store.read(path)?;
        assert!(draft.matches_source(&document));
        assert_eq!(draft.manifest, expected);
        assert_eq!(
            draft.manifest["scenes"][0]["geometry"]["entities"][0]["components"][0]["fields"]
                ["large"]
                .as_u64(),
            Some(u64::MAX)
        );
        let (_, mut reopened) = Document::load(&source)?;
        let manifest = serde_json::to_vec(&draft.manifest)?;
        let baseline = serde_json::to_vec(&expected)?;
        let baseline = Project::read_manifest(baseline.as_slice())?;
        let expected_fraction = baseline.game_variables()["fraction"]
            .number()
            .context("version-one fractional game variable")?;
        reopened.restore_manifest(root.path(), manifest.as_slice())?;
        assert!(reopened.is_dirty());
        assert_eq!(reopened.project().title, title);
        assert_eq!(
            reopened.inspect_scene("level")?.background()[0].to_bits(),
            (-0.0_f32).to_bits()
        );
        assert_eq!(
            reopened.project().game_variables()["fraction"]
                .number()
                .map(f64::to_bits),
            Some(expected_fraction.to_bits())
        );
    }
    assert_eq!(fs::read(source)?, authored);
    Ok(())
}

#[test]
fn recovery_store_caps_the_final_snapshot_envelope() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("project.json");
    fs::write(&source, PROJECT)?;
    let (document, mut session) = Document::load(&source)?;
    let fraction = GameplayNumber::try_from(1e-23).map_err(anyhow::Error::msg)?;
    session.execute(EditCommand::SetGameVariable {
        name: "fraction".into(),
        value: Some(GameplayValue::Number(fraction)),
    })?;
    let store = Store::new(&root.path().join("state"), &document);
    let mut snapshot_with_title = |title| -> Result<_> {
        session.execute(EditCommand::SetProjectTitle { title })?;
        let mut snapshot = Snapshot::from_session(&document, &session)?;
        snapshot.created = UNIX_EPOCH;
        Ok(snapshot)
    };
    let sample = snapshot_with_title("x".into())?;
    let overhead = serde_json::to_vec(&sample)?.len() - 1;
    let title_size = MAX_SNAPSHOT as usize - overhead;
    let snapshot = snapshot_with_title("x".repeat(title_size))?;
    let accepted = store.write(&snapshot, None)?;
    let accepted_bytes = fs::read(accepted.path())?;
    assert_eq!(accepted_bytes.len() as u64, MAX_SNAPSHOT);
    let accepted_manual = store.write_retained(&snapshot, None)?;
    assert_eq!(fs::read(&accepted_manual.path)?, accepted_bytes);

    let oversized = snapshot_with_title("x".repeat(title_size + 1))?;
    assert!(oversized.manifest.get().len() as u64 <= MAX_SNAPSHOT);
    assert_eq!(
        serde_json::to_vec(&oversized)?.len() as u64,
        MAX_SNAPSHOT + 1
    );
    let timed_error = store
        .write(&oversized, Some(&accepted))
        .err()
        .context("Published an oversized timed draft")?;
    let manual_error = store
        .write_retained(&oversized, Some(&accepted_manual))
        .err()
        .context("Published an oversized manual draft")?;
    assert_eq!(timed_error.to_string(), "Recovery copy exceeds 4 MiB");
    assert_eq!(manual_error.to_string(), "Recovery copy exceeds 4 MiB");
    assert_eq!(store.usage()?, (2, 2 * MAX_SNAPSHOT));
    assert_eq!(fs::read(accepted.path())?, accepted_bytes);
    assert_eq!(fs::read(&accepted_manual.path)?, accepted_bytes);

    let timed_path = accepted.path().to_owned();
    drop(accepted);
    let (read, fingerprint) = store.read_for_restore(&timed_path)?;
    assert!(serde_json::to_vec(&read)?.len() as u64 > MAX_SNAPSHOT);
    let (_, mut reopened) = Document::load(&source)?;
    let manifest = serde_json::to_vec(&read.manifest)?;
    let restored = reopened.restore_manifest_with(root.path(), manifest.as_slice(), || {
        store.claim_for_restore(&read, &timed_path, fingerprint)
    })?;
    assert!(reopened.is_dirty());
    assert_eq!(reopened.project().title.len(), title_size);
    assert_ne!(restored.path(), timed_path);
    assert_eq!(fs::read(restored.path())?, accepted_bytes);
    assert_eq!(fs::read(&timed_path)?, accepted_bytes);
    assert_eq!(fs::read(&accepted_manual.path)?, accepted_bytes);
    assert_eq!(store.usage()?, (3, 3 * MAX_SNAPSHOT));
    assert_eq!(fs::read(source)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_store_preserves_the_previous_copy_when_v1_cannot_decode_component_data() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("project.json");
    fs::write(&source, PROJECT)?;
    let (document, mut session) = Document::load(&source)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Recoverable draft".into(),
    })?;
    let store = Store::new(&root.path().join("state"), &document);
    let previous = store.write(&Snapshot::from_session(&document, &session)?, None)?;
    let previous_bytes = fs::read(previous.path())?;
    let previous_usage = store.usage()?;

    let entity = serde_json::from_str(
        r#"{"id":"extended","name":"Extended entity","components":[
            {"type":"zeph/animation-state-machine","version":9,"required":false,
             "fields":{"$serde_json::private::RawValue":17}}]}"#,
    )?;
    session.execute(EditCommand::CreateEntity {
        scene: "level".into(),
        entity,
    })?;
    let compact = serde_json::to_vec(session.project())?;
    Project::read_manifest(compact.as_slice())?;
    let prior_error = serde_json::from_slice::<serde_json::Value>(&compact).unwrap_err();
    let error = Snapshot::from_session(&document, &session)
        .and_then(|snapshot| store.write(&snapshot, Some(&previous)))
        .err()
        .context("Published a draft that the version-one reader cannot decode")?;
    assert_eq!(error.to_string(), prior_error.to_string());
    assert_eq!(store.usage()?, previous_usage);
    assert_eq!(fs::read(previous.path())?, previous_bytes);
    assert_eq!(fs::read(source)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_store_reclaims_abandoned_stages_only_after_writer_unlocks() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, source, snapshot) = draft(root.path(), "first")?;
    let (other, other_source, other_snapshot) = draft(root.path(), "second")?;
    let active = store.write(&snapshot, None)?;
    let other_copy = other.write(&other_snapshot, None)?.path().to_owned();
    assert!(other.write(&other_snapshot, Some(&active)).is_err());
    let legacy = store
        .directory
        .join(format!("{}{:032}-.tmpABC123.json", store.key, 1));
    let bytes = snapshot.bytes()?;
    fs::write(&legacy, &bytes)?;
    let foreign = [
        ".tmpABC123",
        "snapshot-stage-v1-Abcdef01234.tmp",
        "snapshot-stage-v1-Abcdef01234_.tmp",
        "snapshot-stage-v1-Abcdef012345.json",
    ];
    for name in foreign {
        fs::write(store.directory.join(name), b"foreign")?;
    }
    let directory = store.directory.join("snapshot-stage-v1-Abcdef012345.tmp");
    fs::create_dir(&directory)?;
    let finalized = store.usage()?;
    assert_eq!(finalized.0, 3);

    let writer = store.try_lock()?;
    let stage = abandon_stage(&store, &writer, &bytes)?;
    for reader in [&store, &other] {
        assert!(reader.available().is_err());
        assert_eq!(
            reader.usage()?,
            (finalized.0 + 1, finalized.1 + bytes.len() as u64)
        );
        assert_eq!(fs::read(&stage)?, bytes);
    }
    drop(writer);

    let available = store.available()?;
    assert!(available.error.is_none());
    assert_eq!(available.entries.len(), 1);
    assert_eq!(available.entries[0].path, legacy);
    assert!(!stage.try_exists()?);
    assert_eq!(store.usage()?, finalized);
    assert_eq!(fs::read(active.path())?, bytes);
    assert_eq!(fs::read(&legacy)?, bytes);
    assert_eq!(other.available()?.entries[0].path, other_copy);
    assert_eq!(fs::read(&other_copy)?, other_snapshot.bytes()?);
    assert!(directory.is_dir());
    for name in foreign {
        assert_eq!(fs::read(store.directory.join(name))?, b"foreign");
    }
    assert_eq!(fs::read(source)?, PROJECT);
    assert_eq!(fs::read(other_source)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_store_reclaims_stage_without_a_finalized_draft() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, _, _) = draft(root.path(), "first")?;
    let lock = store.try_lock()?;
    let stage = abandon_stage(&store, &lock, b"partial")?;
    drop(lock);

    let available = store.available()?;
    assert!(available.error.is_none());
    assert!(available.entries.is_empty());
    assert!(!stage.try_exists()?);
    assert_eq!(store.usage()?, (0, 0));
    Ok(())
}

#[test]
fn recovery_store_repairs_interrupted_publication_before_staging_again() -> Result<()> {
    use std::time::Duration;

    let root = tempfile::tempdir()?;
    let (store, source, mut snapshot) = draft(root.path(), "first")?;
    for _ in 0..MAX_FILES {
        store.write(&snapshot, None)?;
    }
    let retained = store.usage()?;
    snapshot.created += Duration::from_secs(60);
    let bytes = snapshot.bytes()?;
    let lock = store.try_lock()?;
    let interrupted = store
        .write_locked(&lock, snapshot.created, &bytes, None, CopyKind::Timed)?
        .path()
        .to_owned();
    drop(lock);
    assert_eq!(
        store.usage()?,
        (MAX_FILES + 1, retained.1 + bytes.len() as u64)
    );
    assert_eq!(store.available()?.entries.len(), MAX_FILES + 1);

    let newest = store.write(&snapshot, None)?;
    assert_eq!(store.usage()?.0, MAX_FILES);
    assert_eq!(fs::read(&interrupted)?, bytes);
    assert_eq!(fs::read(newest.path())?, bytes);
    assert_eq!(fs::read(source)?, PROJECT);
    Ok(())
}

#[cfg(windows)]
#[test]
fn recovery_store_preserves_the_new_draft_after_partial_retirement() -> Result<()> {
    use std::{os::windows::fs::OpenOptionsExt as _, time::Duration};

    let root = tempfile::tempdir()?;
    let (store, source, snapshot) = draft(root.path(), "first")?;
    let oldest = store.write(&snapshot, None)?.path().to_owned();
    OpenOptions::new()
        .write(true)
        .open(&oldest)?
        .set_modified(UNIX_EPOCH + Duration::from_secs(60))?;
    let mut snapshot = Snapshot::from_bytes(&snapshot.bytes()?)?;
    snapshot.manifest["title"] = serde_json::Value::String("x".repeat(4_000_000));
    let blocked = store.write(&snapshot, None)?.path().to_owned();
    OpenOptions::new()
        .write(true)
        .open(&blocked)?
        .set_modified(UNIX_EPOCH + Duration::from_secs(120))?;
    for _ in 0..5 {
        store.write(&snapshot, None)?;
    }
    let before = store.usage()?;
    let obstruction = OpenOptions::new().read(true).share_mode(0).open(&blocked)?;
    snapshot.created += Duration::from_secs(60);
    let error = store
        .write(&snapshot, None)
        .err()
        .context("Expected a retirement failure")?;
    assert!(format!("{error:#}").contains("Remove recovery copy"));
    assert!(!oldest.exists());
    assert!(blocked.exists());
    let after = store.usage()?;
    assert_eq!(after.0, before.0);
    assert!(MAX_STORAGE < after.1 && after.1 <= MAX_STORAGE + MAX_SNAPSHOT);
    drop(obstruction);

    let available = store.available()?;
    assert!(available.error.is_none());
    let newest = store.read(&available.entries[0].path)?;
    assert_eq!(newest.created, snapshot.created);
    assert_eq!(newest.manifest, snapshot.manifest);
    let (_, mut session) = Document::load(&source)?;
    let restored = serde_json::to_vec(&newest.manifest)?;
    session.restore_manifest(source.parent().unwrap(), restored.as_slice())?;
    assert_eq!(session.project().title, "x".repeat(4_000_000));
    assert_eq!(fs::read(source)?, PROJECT);
    Ok(())
}

#[cfg(windows)]
#[test]
fn recovery_store_counts_a_stage_when_windows_blocks_its_removal() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;

    let root = tempfile::tempdir()?;
    let (store, source, snapshot) = draft(root.path(), "first")?;
    let copy = store.write(&snapshot, None)?.path().to_owned();
    let bytes = snapshot.bytes()?;
    let lock = store.try_lock()?;
    let stage = abandon_stage(&store, &lock, &bytes)?;
    drop(lock);
    let obstruction = OpenOptions::new().read(true).share_mode(0).open(&stage)?;

    let available = store.available()?;
    assert_eq!(available.entries.len(), 1);
    assert_eq!(available.entries[0].path, copy);
    let error = available.error.context("Expected a stage deletion error")?;
    assert!(format!("{error:#}").contains("Remove abandoned recovery stage"));
    assert_eq!(store.usage()?, (2, 2 * bytes.len() as u64));
    let (read, fingerprint) = store.read_for_restore(&copy)?;
    let restored = store.claim_for_restore(&read, &copy, fingerprint)?;
    assert_eq!(restored.path(), copy);
    let error = store
        .write(&snapshot, Some(&restored))
        .err()
        .context("Expected a blocked recovery write")?;
    assert!(format!("{error:#}").contains("Remove abandoned recovery stage"));
    assert_eq!(fs::read(&copy)?, bytes);
    assert_eq!(fs::read(&source)?, PROJECT);

    drop(obstruction);
    let mut snapshot = read;
    snapshot.manifest["title"] = serde_json::Value::String("New draft".into());
    let denied_replace = OpenOptions::new().read(true).share_mode(0).open(&copy)?;
    assert!(store.write(&snapshot, Some(&restored)).is_err());
    drop(denied_replace);
    assert_eq!(fs::read(&copy)?, bytes);
    let replacement = store.write(&snapshot, Some(&restored))?;
    assert!(!stage.try_exists()?);
    assert_eq!(replacement.path(), copy);
    let bytes = snapshot.bytes()?;
    assert_eq!(store.usage()?, (1, bytes.len() as u64));
    assert_eq!(fs::read(replacement.path())?, bytes);
    drop(restored);
    assert!(store.available()?.entries.is_empty());
    drop(replacement);
    assert_eq!(store.available()?.entries.len(), 1);
    assert_eq!(fs::read(source)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_store_checks_copy_identity_again_when_claiming_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, _, snapshot) = draft(root.path(), "first")?;
    let owned = store.write(&snapshot, None)?;
    let path = owned.path().to_owned();
    let (read, fingerprint) = store.read_for_restore(&path)?;

    let mut snapshot = Snapshot::from_bytes(&snapshot.bytes()?)?;
    snapshot.manifest["title"] = "Updated by a peer".into();
    store.write(&snapshot, Some(&owned))?;
    drop(owned);

    let error = store
        .claim_for_restore(&read, &path, fingerprint)
        .err()
        .context("The stale recovery copy was accepted")?;
    assert!(
        error
            .to_string()
            .contains("changed before it could be restored")
    );
    assert_eq!(store.read(&path)?.manifest["title"], "Updated by a peer");
    Ok(())
}

#[test]
fn recovery_store_retained_write_preserves_a_replaced_copy_at_the_limit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, source, snapshot) = draft(root.path(), "first")?;
    let first = store.write_retained(&snapshot, None)?;
    for index in 0..MAX_FILES - 1 {
        let (other, _, draft) = draft(root.path(), &format!("other-{index}"))?;
        other.write(&draft, None)?;
    }
    let peer = store.claim_retained_for_restore(&first.path, first.fingerprint)?;
    assert_eq!(peer.path(), first.path);
    let mut snapshot = Snapshot::from_bytes(&snapshot.bytes()?)?;
    snapshot.manifest["title"] = "Updated by a peer".into();
    store.write(&snapshot, Some(&peer))?;
    drop(peer);
    let peer_bytes = fs::read(&first.path)?;

    snapshot.manifest["title"] = "Next manual draft".into();
    let held = store.try_lock()?;
    assert!(store.write_retained(&snapshot, Some(&first)).is_err());
    assert_eq!(fs::read(&first.path)?, peer_bytes);
    drop(held);
    let second = store.write_retained(&snapshot, Some(&first))?;
    assert_ne!(first.path, second.path);
    assert_eq!(fs::read(&first.path)?, peer_bytes);
    assert_eq!(
        store.read(&second.path)?.manifest["title"],
        "Next manual draft"
    );
    assert_eq!(store.usage()?.0, MAX_FILES);
    assert_eq!(fs::read(source)?, PROJECT);
    Ok(())
}

#[test]
fn recovery_store_lists_an_oversize_copy_for_its_preview_diagnostic() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (store, _, snapshot) = draft(root.path(), "first")?;
    let path = store.write(&snapshot, None)?.path().to_owned();
    OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len(MAX_SNAPSHOT + 1)?;

    let available = store.available()?;
    assert_eq!(available.entries.len(), 1);
    assert_eq!(available.entries[0].path, path);
    assert!(available.entries[0].fingerprint.is_none());
    let error = store
        .read(&path)
        .err()
        .context("Accepted an oversized draft")?;
    assert!(error.to_string().contains("exceeds 4 MiB"));
    assert_eq!(fs::metadata(path)?.len(), MAX_SNAPSHOT + 1);
    Ok(())
}
