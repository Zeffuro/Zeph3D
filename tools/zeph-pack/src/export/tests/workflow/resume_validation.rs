use super::*;

fn deliver(fixture: &Fixture, delivery: Delivery<'_>, verify: bool) -> Result<Receipt> {
    execute_delivery(
        Request {
            project_root: &fixture.project,
            manifest: PROJECT.as_bytes(),
            player: &fixture.player,
            mode: fixture.export(verify),
        },
        NvidiaExport::default(),
        delivery,
        |_| Ok(()),
    )
}

#[test]
fn resume_rejects_a_validation_level_inconsistent_with_the_target_and_profile() -> Result<()> {
    let foreign = if cfg!(windows) {
        Target::Linux
    } else {
        Target::Windows
    };
    for (target, expected) in [
        (Target::CurrentHost, Validation::Structural),
        (foreign, Validation::RequiresNativeRunner),
    ] {
        let fixture = Fixture::new()?;
        fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
        let hash = file_hash(File::open(&fixture.player)?)?;
        let mut delivery = Delivery {
            target,
            profile: Some("standalone"),
            expected_player_hash: Some(&hash),
            resume: false,
        };
        let original = deliver(&fixture, delivery, false)?;
        assert_eq!(original.evidence.validation, expected);
        let path = fixture.output.join(PACKAGE_RECEIPT);
        let saved = fs::read(&path)?;
        delivery.resume = true;
        for grade in [
            Validation::NativePlayerCheck,
            Validation::Structural,
            Validation::RequiresNativeRunner,
        ] {
            if grade == expected {
                continue;
            }
            let mut record: serde_json::Value = serde_json::from_slice(&saved)?;
            record["validation"] = serde_json::to_value(grade)?;
            let changed = serde_json::to_vec_pretty(&record)?;
            fs::write(&path, &changed)?;
            let error = deliver(&fixture, delivery, false).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("different inputs, profile or validation"),
                "{error}"
            );
            assert_eq!(fs::read(&path)?, changed);
        }
        fs::write(&path, &saved)?;
        assert!(deliver(&fixture, delivery, true).is_err());
        let reused = deliver(&fixture, delivery, false)?;
        assert!(reused.evidence.resumed);
        assert!(!reused.checked_player);
        assert_eq!(reused.evidence.validation, expected);
        assert_eq!(fs::read(&path)?, saved);
    }
    Ok(())
}

#[test]
fn resume_requires_the_same_player_hash_policy_even_when_the_bytes_match() -> Result<()> {
    for pinned in [false, true] {
        let fixture = Fixture::new()?;
        fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
        let hash = file_hash(File::open(&fixture.player)?)?;
        let mut delivery = Delivery {
            expected_player_hash: pinned.then_some(&hash),
            ..Delivery::default()
        };
        let original = deliver(&fixture, delivery, false)?;
        assert_eq!(original.evidence.source_player_hash_verified, pinned);
        let path = fixture.output.join(PACKAGE_RECEIPT);
        let saved = fs::read(&path)?;
        delivery.resume = true;
        delivery.expected_player_hash = (!pinned).then_some(&hash);
        let error = deliver(&fixture, delivery, false).unwrap_err();
        assert!(error.to_string().contains("profile"), "{error}");
        let uppercase = hash.to_ascii_uppercase();
        delivery.expected_player_hash = pinned.then_some(&uppercase);
        let reused = deliver(&fixture, delivery, false)?;
        assert!(reused.evidence.resumed);
        assert_eq!(reused.evidence.source_player_hash_verified, pinned);
        assert_eq!(fs::read(path)?, saved);
    }
    Ok(())
}
