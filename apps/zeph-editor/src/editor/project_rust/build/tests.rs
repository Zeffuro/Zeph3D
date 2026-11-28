use super::*;

#[test]
fn rust_property_snapshot_rejects_source_changes_before_publish() -> Result<()> {
    let root = tempfile::tempdir()?;
    let name = ModuleName::parse("motion")?;
    let id = AssetId::parse("plugin/motion")?;
    let source = scaffold(root.path(), &name)?;
    fs::write(&source, "//@property {\"name\":\"rate\",\"default\":1}\n")?;
    let snapshot = SourceSnapshot::read(root.path(), &id)?;
    snapshot.verify(root.path(), &id)?;
    fs::write(&source, "//@property {\"name\":\"rate\",\"default\":2}\n")?;
    assert_stale_source(snapshot.verify(root.path(), &id));
    Ok(())
}

#[test]
fn project_rust_candidate_rejects_external_sibling_changes_before_publish() -> Result<()> {
    let root = tempfile::tempdir()?;
    let name = ModuleName::parse("motion")?;
    let id = AssetId::parse("plugin/motion")?;
    let source = scaffold(root.path(), &name)?;
    let dir = source.parent().unwrap().join("motion");
    fs::create_dir(&dir)?;
    let sibling = dir.join("speed.rs");
    fs::write(&sibling, "pub const SPEED: f32 = 0.1;\n")?;
    let candidate = Candidate {
        wasm: Vec::new(),
        source: SourceSnapshot::read(root.path(), &id)?,
    };
    candidate.verify_source(root.path(), &id)?;

    let added = dir.join("direction.rs");
    fs::write(&added, "pub const DIRECTION: f32 = 1.0;\n")?;
    assert_stale_source(candidate.verify_source(root.path(), &id));
    fs::remove_file(&added)?;
    candidate.verify_source(root.path(), &id)?;

    let modified = fs::metadata(&sibling)?.modified()?;
    fs::write(&sibling, "pub const SPEED: f32 = 0.2;\n")?;
    OpenOptions::new()
        .write(true)
        .open(&sibling)?
        .set_modified(modified)?;
    assert_eq!(fs::metadata(&sibling)?.modified()?, modified);
    assert_stale_source(candidate.verify_source(root.path(), &id));
    fs::remove_file(&sibling)?;
    assert_stale_source(candidate.verify_source(root.path(), &id));
    Ok(())
}

fn assert_stale_source(result: Result<()>) {
    let error = result.unwrap_err();
    assert!(format!("{error:#}").contains("Rust source changed during the build"));
}

#[test]
fn project_rust_rejects_invalid_sibling_before_starting_cargo() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let name = ModuleName::parse("motion")?;
    let source = scaffold(temp.path(), &name)?;
    let sibling = source.with_file_name("speed.rs");
    fs::write(&sibling, b"pub const SPEED: f32 = \0;")?;

    let state = temp.path().join("state");
    let mut log = String::new();
    let error = build(
        temp.path(),
        &state,
        &name,
        false,
        &AtomicBool::new(false),
        &mut log,
    )
    .err()
    .context("invalid sibling source was accepted")?;
    let details = format!("{error:#}");
    assert!(
        details.contains("speed.rs") && details.contains("NUL byte"),
        "{details}"
    );
    assert!(!state.exists());
    assert!(log.is_empty());
    Ok(())
}

#[test]
fn project_rust_scaffold_preserves_existing_sources() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let name = ModuleName::parse("simple_motion_1")?;
    let source = scaffold(temp.path(), &name)?;
    assert_eq!(source, require_source(temp.path(), &name)?);
    assert!(source.ends_with("source/rust/simple_motion_1/src/lib.rs"));
    let crate_dir = source.parent().and_then(Path::parent).unwrap();
    scaffold::require_crate(crate_dir, &name)?;

    fs::write(&source, "Keep this change")?;
    assert!(scaffold(temp.path(), &name).is_err());
    assert_eq!(fs::read_to_string(source)?, "Keep this change");
    for bad in [
        "",
        "A",
        "up/one",
        "up\\one",
        "../escape",
        "aux",
        "com1",
        "a.b",
    ] {
        assert!(ModuleName::parse(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn project_rust_rejects_build_configuration_edits_before_cargo() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let name = ModuleName::parse("motion")?;
    let source = scaffold(temp.path(), &name)?;
    let crate_dir = source.parent().and_then(Path::parent).unwrap();
    let manifest = crate_dir.join("Cargo.toml");
    let original = fs::read_to_string(&manifest)?;
    fs::write(&manifest, original.replace('\n', "\r\n"))?;
    scaffold::require_crate(crate_dir, &name)?;
    fs::write(
        &manifest,
        original.replace("build = false", "build = \"native.rs\""),
    )?;

    let state = temp.path().join("state");
    let mut log = String::new();
    let error = build(
        temp.path(),
        &state,
        &name,
        false,
        &AtomicBool::new(false),
        &mut log,
    )
    .err()
    .context("modified Cargo.toml was accepted")?;
    assert!(
        error
            .to_string()
            .contains("Restore the generated Cargo.toml"),
        "{error:#}"
    );
    assert!(!state.exists());
    assert!(log.is_empty());
    Ok(())
}

#[test]
fn project_rust_incremental_can_be_enabled_independently_of_the_manifest() {
    let path = Path::new("unused");
    for (enabled, expected) in [(false, "0"), (true, "1")] {
        let command = cargo_command(path, path, path, path, path, enabled);
        assert_eq!(
            command
                .get_envs()
                .find(|(name, _)| *name == "CARGO_INCREMENTAL")
                .and_then(|(_, value)| value),
            Some(std::ffi::OsStr::new(expected)),
        );
    }
}

#[test]
fn project_rust_candidate_rejects_invalid_and_oversized_wasm() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let targets = temp.path().canonicalize()?;
    let release = targets.join(TARGET).join("release");
    fs::create_dir_all(&release)?;
    let artifact = release.join("motion.wasm");
    assert!(read_artifact(&targets, &artifact).is_err());
    fs::write(&artifact, b"\0asm\0\0\0\0")?;
    assert!(read_artifact(&targets, &artifact).is_err());
    let header = b"\0asm\x01\0\0\0";
    fs::write(&artifact, header)?;
    assert_eq!(read_artifact(&targets, &artifact)?, header);
    let mut oversized = header.to_vec();
    oversized.resize(zeph_asset::MAX_WASM_PLUGIN_BYTES + 1, 0);
    fs::write(&artifact, oversized)?;
    assert!(read_artifact(&targets, &artifact).is_err());
    Ok(())
}

#[test]
fn project_rust_keeps_a_bounded_log_tail() -> Result<()> {
    use std::io::Write;

    let mut log = tempfile::tempfile()?;
    log.write_all(&vec![b'a'; LOG_TAIL as usize])?;
    log.write_all(b"\ncompiler diagnostic\n")?;
    let text = read_log(&mut log)?;
    assert!(text.starts_with("[Earlier Cargo output omitted]\n"));
    assert!(text.ends_with("\ncompiler diagnostic\n"));
    Ok(())
}

#[test]
fn project_rust_cancels_before_spawning_cargo() -> Result<()> {
    let mut command = Command::new("an executable that does not exist");
    let capture = tempfile::tempfile()?;
    let error = run(&mut command, &capture, &AtomicBool::new(true)).unwrap_err();
    assert_eq!(error.to_string(), "Rust build cancelled");
    Ok(())
}

#[cfg(unix)]
#[test]
fn project_rust_refuses_source_and_crate_directory_symlinks() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let external = tempfile::tempdir()?;
    let motion = ModuleName::parse("motion")?;
    let source = scaffold(temp.path(), &motion)?;
    let outside = external.path().join("outside.rs");
    fs::write(&outside, "unchanged")?;
    fs::remove_file(&source)?;
    std::os::unix::fs::symlink(&outside, &source)?;
    assert!(require_source(temp.path(), &motion).is_err());

    let other = ModuleName::parse("other")?;
    let modules = temp.path().join("source/rust");
    std::os::unix::fs::symlink(external.path(), modules.join(other.as_str()))?;
    assert!(scaffold(temp.path(), &other).is_err());
    assert!(require_source(temp.path(), &other).is_err());
    assert_eq!(fs::read_to_string(outside)?, "unchanged");
    Ok(())
}
