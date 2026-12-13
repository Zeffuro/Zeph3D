use super::*;

fn export(fixture: &Fixture, resume: bool) -> Result<Receipt> {
    execute_delivery(
        Request {
            project_root: &fixture.project,
            manifest: PROJECT.as_bytes(),
            player: &fixture.player,
            mode: Mode::Export {
                output: &fixture.output,
                verify: false,
            },
        },
        NvidiaExport::default(),
        Delivery {
            resume,
            ..Delivery::default()
        },
        |_| Ok(()),
    )
}

fn fixture() -> Result<Fixture> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    Ok(fixture)
}

#[test]
fn export_launch_verifies_original_manifest_bytes_and_resumed_receipt() -> Result<()> {
    let fixture = fixture()?;
    let receipt = export(&fixture, false)?;
    let resumed = export(&fixture, true)?;
    assert!(resumed.evidence.resumed);
    let player = fixture
        .output
        .join(Target::CurrentHost.player_name())
        .canonicalize()?;
    assert_eq!(receipt.verify_launch()?, player);
    assert_eq!(resumed.verify_launch()?, player);

    let manifest = fixture.output.join(MANIFEST);
    let original = fs::read(&manifest)?;
    let mut changed = original.clone();
    let whitespace = changed.iter_mut().find(|byte| **byte == b'\n').unwrap();
    *whitespace = b' ';
    fs::write(&manifest, &changed)?;
    assert!(Project::load(&fixture.output).is_ok());
    for candidate in [&receipt, &resumed] {
        let error = candidate.verify_launch().unwrap_err().to_string();
        assert!(
            error.contains("Packaged file project.json changed since export"),
            "{error}"
        );
    }
    assert_eq!(fs::read(&manifest)?, changed);

    fs::write(&manifest, &original)?;
    assert_eq!(receipt.verify_launch()?, player);
    assert_eq!(resumed.verify_launch()?, player);

    let extra = fixture.output.join("unlisted.txt");
    fs::write(&extra, b"extra")?;
    let error = receipt.verify_launch().unwrap_err().to_string();
    assert!(
        error.contains("Unexpected package entry unlisted.txt"),
        "{error}"
    );
    assert_eq!(fs::read(extra)?, b"extra");
    Ok(())
}

#[test]
fn export_launch_rejects_rewritten_assembly_receipt() -> Result<()> {
    let fixture = fixture()?;
    let receipt = export(&fixture, false)?;
    let path = fixture.output.join(PACKAGE_RECEIPT);
    let original = fs::read(&path)?;
    let mut reformatted = original.clone();
    *reformatted.iter_mut().find(|byte| **byte == b'\n').unwrap() = b' ';
    fs::write(&path, &reformatted)?;
    let error = receipt.verify_launch().unwrap_err().to_string();
    assert!(
        error.contains("The assembly receipt changed since export"),
        "{error}"
    );

    let player_name = Target::CurrentHost.player_name();
    let replacement = b"replacement player";
    let replacement_hash = blake3::hash(replacement).to_hex().to_string();
    let mut record: serde_json::Value = serde_json::from_slice(&original)?;
    record["player_blake3"] = replacement_hash.clone().into();
    let entry = record["content"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["path"] == player_name)
        .unwrap();
    let original_bytes = entry["bytes"].as_u64().unwrap();
    entry["blake3"] = replacement_hash.into();
    entry["bytes"] = replacement.len().into();
    record["bytes"] = (receipt.bytes - original_bytes + replacement.len() as u64).into();
    let repaired = serde_json::to_vec_pretty(&record)?;
    fs::write(fixture.output.join(player_name), replacement)?;
    fs::write(&path, &repaired)?;

    let error = receipt.verify_launch().unwrap_err().to_string();
    assert!(
        error.contains("The assembly receipt changed since export"),
        "{error}"
    );
    assert_eq!(fs::read(path)?, repaired);
    assert_eq!(fs::read(fixture.output.join(player_name))?, replacement);
    Ok(())
}

#[cfg(unix)]
#[test]
fn export_launch_requires_executable_packaged_player() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture()?;
    let receipt = export(&fixture, false)?;
    let player = receipt.verify_launch()?;
    let permissions = fs::metadata(&player)?.permissions();
    fs::set_permissions(
        &player,
        fs::Permissions::from_mode(permissions.mode() & !0o111),
    )?;
    let error = receipt.verify_launch().unwrap_err().to_string();
    assert!(error.contains("is no longer executable"), "{error}");

    fs::set_permissions(&player, permissions)?;
    assert_eq!(receipt.verify_launch()?, player);
    Ok(())
}
