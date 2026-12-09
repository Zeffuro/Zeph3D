use super::*;

#[cfg(windows)]
#[test]
fn export_output_directory_uses_the_existing_windows_spelling() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let delivery = fixture.root.path().join("delivery");
    let uppercase = fixture.root.path().join("DELIVERY");
    let run = |output, resume| {
        execute_delivery(
            Request {
                project_root: &fixture.project,
                manifest: PROJECT.as_bytes(),
                player: &fixture.player,
                mode: Mode::Export {
                    output,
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
    };
    let exported = run(&delivery, false)?;
    let paths = exported
        .evidence
        .content
        .iter()
        .map(|entry| entry.path.as_str())
        .chain([PACKAGE_RECEIPT]);
    let package = paths
        .map(|path| Ok((path, fs::read(delivery.join(path))?)))
        .collect::<Result<Vec<_>>>()?;

    check_destination(&fixture.project, &uppercase, true)?;
    let reused = run(&uppercase, true)?;
    assert!(reused.evidence.resumed);
    assert_eq!(reused.output, exported.output);
    assert_eq!(reused.player, exported.player);
    for (path, bytes) in package {
        assert_eq!(fs::read(delivery.join(path))?, bytes, "{path}");
    }

    let error = check_native(&uppercase, &"0".repeat(64)).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Assembly receipt BLAKE3 does not match")
    );

    let source_alias = fixture.root.path().join("PROJECT INPUT");
    let error = check_destination(&fixture.project, &source_alias, true).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("replacement cannot contain the source project")
    );

    let manifest = delivery.join(MANIFEST);
    let parked = delivery.join("parked.json");
    fs::rename(&manifest, &parked)?;
    fs::rename(&parked, delivery.join("PROJECT.JSON"))?;
    let error = run(&uppercase, true).unwrap_err();
    assert!(error.to_string().contains("resolves to a different path"));
    Ok(())
}

#[cfg(any(windows, unix))]
#[test]
fn export_output_directory_rejects_a_directory_link_to_a_package() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let package = fixture.root.path().join("delivery");
    let alias = fixture.root.path().join("alias");
    pack(&fixture.player, &fixture.project, &package)?;
    let expected = fs::read(package.join(PACKAGE_RECEIPT))?;

    #[cfg(windows)]
    {
        let junction = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J", "alias", "delivery"])
            .current_dir(fixture.root.path())
            .output()?;
        ensure!(
            junction.status.success(),
            "Create test junction: {}",
            String::from_utf8_lossy(&junction.stderr)
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&package, &alias)?;
    assert!(alias.is_dir());
    let error = check_native(&alias, &"0".repeat(64)).unwrap_err();
    assert!(error.to_string().contains("ordinary output directory"));
    let error = check_destination(&fixture.project, &alias, true).unwrap_err();
    assert!(error.to_string().contains("ordinary output directory"));
    let error = execute_delivery(
        Request {
            project_root: &fixture.project,
            manifest: PROJECT.as_bytes(),
            player: &fixture.player,
            mode: Mode::Export {
                output: &alias,
                verify: false,
            },
        },
        NvidiaExport::default(),
        Delivery {
            resume: true,
            ..Delivery::default()
        },
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("ordinary output directory"));
    assert_eq!(fs::read(package.join(PACKAGE_RECEIPT))?, expected);
    Ok(())
}
