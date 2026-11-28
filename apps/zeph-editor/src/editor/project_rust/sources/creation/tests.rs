use super::*;

fn fixture() -> Result<(tempfile::TempDir, PathBuf, AssetId, PathBuf)> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let src = root.join("source/rust/motion/src");
    fs::create_dir_all(&src)?;
    fs::write(src.join("lib.rs"), "#![no_std]\r\n// mod helper;")?;
    Ok((directory, root, AssetId::parse("plugin/motion")?, src))
}

#[test]
fn rust_module_creation_keeps_portable_names_and_real_declaration_conflicts() -> Result<()> {
    for name in [
        "",
        "air-speed",
        "../outside",
        "Air",
        "1air",
        "con",
        "lpt9",
        "mod",
        "gen",
        "lib",
    ] {
        assert!(module_name(name).is_err(), "{name}");
    }
    assert_eq!(module_name("air_speed2")?, Path::new("air_speed2.rs"));
    let (_temporary, root, id, src) = fixture()?;
    let entry = src.join("lib.rs");
    assert!(declare_module("#[cfg(test)] mod r#helper {}", "helper").is_err());
    assert!(declare_module("mod outer { mod helper; }", "helper").is_ok());
    assert!(declare_module("fn broken(", "helper").is_err());

    fs::write(src.join("HELPER.RS"), "keep")?;
    let save = |_: &Path, _: &str, _: &str| panic!("must reject before saving");
    assert!(create_module(&root, &id, "helper", None, save).is_err());
    assert_eq!(fs::read_to_string(src.join("HELPER.RS"))?, "keep");
    fs::remove_file(src.join("HELPER.RS"))?;
    fs::create_dir(src.join("helper"))?;
    fs::write(src.join("helper/mod.rs"), "keep")?;
    assert!(create_module(&root, &id, "helper", None, save).is_err());
    assert!(!src.join("helper.rs").exists());
    fs::remove_file(src.join("helper/mod.rs"))?;

    let (module, result) = create_module(&root, &id, "helper", None, |path, saved, next| {
        assert_eq!(path, entry);
        assert_eq!(saved, "#![no_std]\r\n// mod helper;");
        fs::write(path, next)?;
        Ok(())
    })?;
    assert_eq!(fs::read(src.join(module))?, b"");
    assert_eq!(result, "#![no_std]\r\n// mod helper;\r\nmod helper;\r\n");
    assert_eq!(fs::read_to_string(entry)?, result);
    Ok(())
}

#[test]
fn rust_module_creation_rolls_back_only_its_unchanged_file() -> Result<()> {
    let (_temporary, root, id, src) = fixture()?;
    let entry = src.join("lib.rs");
    let before = fs::read_to_string(&entry)?;
    let draft = "#![no_std]\r\nfn local() {}\r\n";
    let snapshot = Some((entry.as_path(), before.as_str(), draft));
    let first = create_module(&root, &id, "helper", snapshot, |path, saved, next| {
        assert_eq!(path, entry);
        assert_eq!(saved, before);
        assert!(next.contains(draft));
        assert!(src.join("helper.rs").is_file());
        anyhow::bail!("Entry write failed")
    });
    assert_eq!(first.unwrap_err().to_string(), "Entry write failed");
    assert!(!src.join("helper.rs").exists());
    assert_eq!(fs::read_to_string(&entry)?, before);

    let second = create_module(&root, &id, "helper", snapshot, |_, _, _| {
        fs::write(src.join("helper.rs"), "fn external_edit() {}")?;
        anyhow::bail!("Entry write failed")
    });
    assert!(format!("{:#}", second.unwrap_err()).contains("changed during creation"));
    assert_eq!(
        fs::read_to_string(src.join("helper.rs"))?,
        "fn external_edit() {}"
    );
    assert_eq!(fs::read_to_string(&entry)?, before);
    Ok(())
}

#[test]
fn rust_module_creation_serializes_different_module_names_for_one_entry() -> Result<()> {
    let (_temporary, root, id, src) = fixture()?;
    let entry = src.join("lib.rs");
    let owned = lock_entry(&entry)?;
    let blocked = create_module(&root, &id, "helper", None, |_, _, _| {
        panic!("entry is locked")
    });
    assert!(blocked.unwrap_err().to_string().contains("Another editor"));
    assert!(!src.join("helper.rs").exists());
    drop(owned);
    for name in ["helper", "other"] {
        create_module(&root, &id, name, None, |path, _, next| {
            Ok(fs::write(path, next)?)
        })?;
    }
    assert!(fs::read_to_string(entry)?.ends_with("mod helper;\r\nmod other;\r\n"));
    Ok(())
}
