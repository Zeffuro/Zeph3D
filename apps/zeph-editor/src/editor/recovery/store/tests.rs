use zeph_render::editing::EditCommand;

use super::*;

const PROJECT: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"level",
    "scenes":[{"id":"level","title":"Level","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]
}"#;

fn draft(root: &Path, project: &str) -> Result<(Store, PathBuf, Snapshot)> {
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
        .write_locked(&lock, &snapshot, &bytes, None, CopyKind::Timed)?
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
    let (store, source, mut snapshot) = draft(root.path(), "first")?;
    let oldest = store.write(&snapshot, None)?.path().to_owned();
    OpenOptions::new()
        .write(true)
        .open(&oldest)?
        .set_modified(UNIX_EPOCH + Duration::from_secs(60))?;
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
    let (store, source, mut snapshot) = draft(root.path(), "first")?;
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
    let (_, fingerprint) = store.read_for_restore(&copy)?;
    let restored = store.claim_for_restore(&snapshot, &copy, fingerprint)?;
    assert_eq!(restored.path(), copy);
    let error = store
        .write(&snapshot, Some(&restored))
        .err()
        .context("Expected a blocked recovery write")?;
    assert!(format!("{error:#}").contains("Remove abandoned recovery stage"));
    assert_eq!(fs::read(&copy)?, bytes);
    assert_eq!(fs::read(&source)?, PROJECT);

    drop(obstruction);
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
    let (store, _, mut snapshot) = draft(root.path(), "first")?;
    let owned = store.write(&snapshot, None)?;
    let path = owned.path().to_owned();
    let (read, fingerprint) = store.read_for_restore(&path)?;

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
    let (store, source, mut snapshot) = draft(root.path(), "first")?;
    let first = store.write_retained(&snapshot, None)?;
    for index in 0..MAX_FILES - 1 {
        let (other, _, draft) = draft(root.path(), &format!("other-{index}"))?;
        other.write(&draft, None)?;
    }
    let peer = store.claim_retained_for_restore(&first.path, first.fingerprint)?;
    assert_eq!(peer.path(), first.path);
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
