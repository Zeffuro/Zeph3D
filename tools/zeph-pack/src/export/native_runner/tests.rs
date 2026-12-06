use super::*;

use crate::export::{ContentFile, Evidence, MANIFEST, PACKAGE_RECEIPT, receipt::PackageRecord};

fn linux_player() -> [u8; 64] {
    let mut elf = [0; 64];
    elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    elf[16..20].copy_from_slice(&[2, 0, 62, 0]);
    elf[24] = 1;
    elf
}

fn write_package(output: &Path, target: Target, player: &[u8]) -> Result<String> {
    fs::create_dir_all(output.join(ASSETS))?;
    let mut content = Vec::new();
    for (name, data) in [(MANIFEST, b"{}".as_slice()), (target.player_name(), player)] {
        fs::write(output.join(name), data)?;
        content.push(ContentFile {
            path: name.into(),
            bytes: data.len() as u64,
            blake3: blake3::hash(data).to_hex().to_string(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            output.join(target.player_name()),
            fs::Permissions::from_mode(0o700),
        )?;
    }
    let player_blake3 = content[1].blake3.clone();
    let evidence = Evidence {
        version: VERSION,
        target,
        build_host: "test".into(),
        player_source: target.player_name().into(),
        player_source_blake3: player_blake3.clone(),
        player_blake3,
        source_player_hash_verified: true,
        profile_blake3: String::new(),
        validation: Validation::RequiresNativeRunner,
        needs_executable_permission: false,
        started_at: SystemTime::UNIX_EPOCH,
        validated_at: SystemTime::UNIX_EPOCH,
        resumed: false,
        content,
    };
    let bytes = serde_json::to_vec_pretty(&PackageRecord {
        manifest_hash: "example",
        files: evidence.content.len(),
        bytes: evidence.content.iter().map(|file| file.bytes).sum(),
        evidence: &evidence,
    })?;
    fs::write(output.join(PACKAGE_RECEIPT), &bytes)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

#[test]
fn native_runner_requires_the_trusted_assembly_and_target_host() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let package = scratch.path().join("package");
    let foreign = if cfg!(windows) {
        Target::Linux
    } else {
        Target::Windows
    };
    let hash = write_package(&package, foreign, &linux_player())?;
    let wrong = "0".repeat(64);
    let error = check_native(&package, &wrong).unwrap_err();
    assert!(error.to_string().contains("BLAKE3 does not match"));
    let error = check_native(&package, &hash).unwrap_err();
    assert!(error.to_string().contains("must be checked on its"));
    Ok(())
}

#[test]
fn native_runner_matches_a_returned_check_to_the_exact_assembly_and_player() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let package = scratch.path().canonicalize()?.join("package");
    let hash = write_package(&package, Target::Linux, &linux_player())?;
    let player = package.join("zeph-player");
    let path = returned_path(&package)?;
    let review = || returned_check(&package, &player, Target::Linux, hash.clone()).review;
    assert_eq!(review(), None);
    let mut receipt = NativeReceipt {
        version: VERSION,
        target: Target::Linux,
        architecture: "x86_64".into(),
        assembly_blake3: hash.clone(),
        validation: Validation::NativePlayerCheck,
        started_at: ReceiptTimestamp {
            secs_since_epoch: 17,
            nanos_since_epoch: 531,
        },
        validated_at: ReceiptTimestamp {
            secs_since_epoch: 18,
            nanos_since_epoch: 533,
        },
    };
    fs::write(&path, serde_json::to_vec(&receipt)?)?;
    assert_eq!(review(), Some(NativeReview::Accepted(receipt.clone())));
    receipt.validated_at.nanos_since_epoch = 1_000_000_000;
    fs::write(&path, serde_json::to_vec(&receipt)?)?;
    assert!(matches!(review(), Some(NativeReview::Rejected(_))));
    receipt.validated_at.nanos_since_epoch = 533;
    receipt.architecture = "aarch64".into();
    fs::write(&path, serde_json::to_vec(&receipt)?)?;
    assert!(matches!(review(), Some(NativeReview::Rejected(_))));
    receipt.architecture = "x86_64".into();
    receipt.assembly_blake3 = "0".repeat(64);
    fs::write(&path, serde_json::to_vec(&receipt)?)?;
    assert!(matches!(review(), Some(NativeReview::Rejected(_))));
    assert_eq!(
        resume::assembly_bytes(&package).map(|bytes| blake3::hash(&bytes).to_hex().to_string())?,
        hash
    );
    Ok(())
}

#[test]
fn native_runner_matches_only_architectures_in_a_universal_player() -> Result<()> {
    let mut universal = [0; 128];
    universal[..8].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2]);
    for (index, (cpu, subtype)) in [(0x0100_0007_u32, 3_u32), (0x0100_000c, 0)]
        .into_iter()
        .enumerate()
    {
        let offset = 64 + index * 32;
        let record = 8 + index * 20;
        for (field, value) in [cpu, subtype, offset as u32, 32, 5].into_iter().enumerate() {
            let start = record + field * 4;
            universal[start..start + 4].copy_from_slice(&value.to_be_bytes());
        }
        universal[offset..offset + 4].copy_from_slice(b"\xcf\xfa\xed\xfe");
        universal[offset + 4..offset + 8].copy_from_slice(&cpu.to_le_bytes());
        universal[offset + 8..offset + 12].copy_from_slice(&subtype.to_le_bytes());
        universal[offset + 12] = 2;
    }

    let scratch = tempfile::tempdir()?;
    let package = scratch.path().canonicalize()?.join("package");
    let hash = write_package(&package, Target::Macos, &universal)?;
    let player = package.join(Target::Macos.player_name());
    let path = returned_path(&package)?;
    let mut receipt = NativeReceipt {
        version: VERSION,
        target: Target::Macos,
        architecture: String::new(),
        assembly_blake3: hash.clone(),
        validation: Validation::NativePlayerCheck,
        started_at: ReceiptTimestamp {
            secs_since_epoch: 17,
            nanos_since_epoch: 531,
        },
        validated_at: ReceiptTimestamp {
            secs_since_epoch: 18,
            nanos_since_epoch: 533,
        },
    };
    for (architecture, arch_name) in [("x86_64", "x86_64"), ("aarch64", "arm64")] {
        receipt.architecture = architecture.into();
        fs::write(&path, serde_json::to_vec(&receipt)?)?;
        assert_eq!(
            returned_check(&package, &player, Target::Macos, hash.clone()).review,
            Some(NativeReview::Accepted(receipt.clone()))
        );
        let header = player_for_architecture(&player, Target::Macos, architecture)?.unwrap();
        let command = command_for_header(&player, header, architecture)?;
        assert_eq!(command.get_program(), "/usr/bin/arch");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("-arch"),
                std::ffi::OsStr::new(arch_name),
                player.as_os_str()
            ]
        );
    }
    receipt.architecture = "arm".into();
    fs::write(&path, serde_json::to_vec(&receipt)?)?;
    assert!(matches!(
        returned_check(&package, &player, Target::Macos, hash).review,
        Some(NativeReview::Rejected(_))
    ));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn native_runner_rejects_modified_and_unlisted_files_before_launching() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let package = scratch.path().join("package");
    let hash = write_package(&package, Target::Linux, &linux_player())?;
    fs::write(package.join(MANIFEST), b"[]")?;
    let error = check_native(&package, &hash).unwrap_err();
    assert!(error.to_string().contains("changed since export"));
    fs::write(package.join(MANIFEST), b"{}")?;
    fs::write(package.join("unlisted"), b"extra")?;
    let error = check_native(&package, &hash).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Unexpected package entry unlisted")
    );
    Ok(())
}
