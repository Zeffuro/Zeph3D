use super::*;

mod resume_validation;

#[test]
fn export_receipt_resume_matches_inputs_and_checks_every_packaged_file() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let staged_bytes = std::cell::Cell::new(0);
    let run = |delivery| {
        execute_delivery(
            Request {
                project_root: &fixture.project,
                manifest: PROJECT.as_bytes(),
                player: &fixture.player,
                mode: fixture.export(false),
            },
            NvidiaExport::default(),
            delivery,
            |progress| {
                staged_bytes.set(progress.staged_bytes);
                Ok(())
            },
        )
    };
    let first = run(Delivery::default())?;
    assert_eq!(staged_bytes.get(), first.bytes);
    let saved = fs::read(fixture.output.join(".zeph-export-receipt.json"))?;
    let reused = run(Delivery {
        resume: true,
        ..Delivery::default()
    })?;
    assert!(reused.evidence.resumed);
    assert_eq!(
        staged_bytes.get(),
        0,
        "Resume must hash ordinary files in place"
    );
    assert_eq!(first.evidence.content, reused.evidence.content);
    let changed = run(Delivery {
        profile: Some("checked"),
        resume: true,
        ..Delivery::default()
    })
    .unwrap_err();
    assert!(format!("{changed:#}").contains("different inputs, profile or validation"));
    assert_eq!(
        fs::read(fixture.output.join(".zeph-export-receipt.json"))?,
        saved
    );
    fs::write(fixture.output.join("Font Notices.txt"), b"modified notice")?;
    let changed = run(Delivery {
        resume: true,
        ..Delivery::default()
    })
    .unwrap_err();
    assert!(format!("{changed:#}").contains("changed since export"));
    assert_eq!(
        fs::read(fixture.output.join("Font Notices.txt"))?,
        b"modified notice"
    );
    Ok(())
}

#[test]
fn export_receipt_resume_rejects_incorrect_package_totals() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let run = |resume| {
        execute_delivery(
            Request {
                project_root: &fixture.project,
                manifest: PROJECT.as_bytes(),
                player: &fixture.player,
                mode: fixture.export(false),
            },
            NvidiaExport::default(),
            Delivery {
                resume,
                ..Delivery::default()
            },
            |_| Ok(()),
        )
    };
    let exported = run(false)?;
    let receipt_path = fixture.output.join(PACKAGE_RECEIPT);
    let saved = fs::read(&receipt_path)?;
    let output_names = names(&fixture.output)?;
    let content = exported
        .evidence
        .content
        .iter()
        .map(|entry| {
            let path = fixture.output.join(&entry.path);
            let bytes = fs::read(&path)?;
            Ok((path, bytes))
        })
        .collect::<Result<Vec<_>>>()?;
    let resumed = run(true)?;
    assert!(resumed.evidence.resumed);
    assert_eq!(resumed.files, content.len());
    assert_eq!(
        resumed.bytes,
        content
            .iter()
            .map(|(_, bytes)| bytes.len() as u64)
            .sum::<u64>()
    );
    assert_eq!(fs::read(&receipt_path)?, saved);

    for (field, wrong_total) in [
        ("files", serde_json::Value::from(exported.files + 1)),
        ("bytes", serde_json::Value::from(exported.bytes + 1)),
    ] {
        let mut record: serde_json::Value = serde_json::from_slice(&saved)?;
        record[field] = wrong_total;
        let modified = serde_json::to_vec_pretty(&record)?;
        fs::write(&receipt_path, &modified)?;

        let error = run(true).unwrap_err().to_string();
        assert!(
            error.contains("disagrees about its package totals"),
            "{field}: {error}"
        );
        assert_eq!(fs::read(&receipt_path)?, modified);
        assert_eq!(names(&fixture.output)?, output_names);
        for (path, bytes) in &content {
            assert_eq!(fs::read(path)?, *bytes, "{}", path.display());
        }
    }
    Ok(())
}

#[test]
fn export_receipt_resume_refuses_a_rehashed_replacement_local_player() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let run = |resume| {
        execute_delivery(
            Request {
                project_root: &fixture.project,
                manifest: PROJECT.as_bytes(),
                player: &fixture.player,
                mode: fixture.export(false),
            },
            NvidiaExport::default(),
            Delivery {
                resume,
                ..Delivery::default()
            },
            |_| Ok(()),
        )
    };
    let original = run(false)?;
    let replacement = b"replacement player";
    replace_receipt_player(&fixture.output, Target::CurrentHost, replacement)?;
    let error = run(true).unwrap_err().to_string();
    assert!(
        error.contains("does not match the expected bundle"),
        "{error}"
    );
    assert_eq!(fs::read(original.player.unwrap())?, replacement);
    Ok(())
}

#[test]
fn native_runner_resume_refuses_a_rehashed_replacement_cross_target_player() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let target = if cfg!(windows) {
        Target::Linux
    } else {
        Target::Windows
    };
    let expected = file_hash(File::open(&fixture.player)?)?;
    let run = |resume| {
        execute_delivery(
            Request {
                project_root: &fixture.project,
                manifest: PROJECT.as_bytes(),
                player: &fixture.player,
                mode: fixture.export(false),
            },
            NvidiaExport::default(),
            Delivery {
                target,
                expected_player_hash: Some(&expected),
                profile: None,
                resume,
            },
            |_| Ok(()),
        )
    };
    let original = run(false)?;
    assert_eq!(
        original.evidence.validation,
        Validation::RequiresNativeRunner
    );
    assert!(run(true)?.evidence.resumed);
    replace_receipt_player(&fixture.output, target, b"replacement player")?;
    let error = run(true).unwrap_err().to_string();
    assert!(
        error.contains("does not match the verified cross-target artifact"),
        "{error}"
    );
    Ok(())
}

fn replace_receipt_player(output: &Path, target: Target, replacement: &[u8]) -> Result<()> {
    let path = output.join(PACKAGE_RECEIPT);
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let replacement_hash = blake3::hash(replacement).to_hex().to_string();
    record["player_blake3"] = replacement_hash.clone().into();
    let entry = record["content"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["path"] == target.player_name())
        .unwrap();
    entry["blake3"] = replacement_hash.into();
    entry["bytes"] = replacement.len().into();
    fs::write(output.join(target.player_name()), replacement)?;
    fs::write(path, serde_json::to_vec_pretty(&record)?)?;
    Ok(())
}

#[cfg(unix)]
const CHECKED_FIXTURE_REPORT: &str =
    "printf '%s\\n' 'beacon: 3 vertices' 'repeat: 3 vertices' 'Checked 2 scene(s)'";

#[cfg(unix)]
#[test]
fn local_export_resume_requires_executable_packaged_player() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    for (profile, verify) in [("standalone", false), ("checked", true)] {
        let fixture = Fixture::new()?;
        fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
        fs::write(
            &fixture.player,
            format!(
                "#!/bin/sh\n[ \"$1\" = --check-project ] || exit 29\n{CHECKED_FIXTURE_REPORT}\n"
            ),
        )?;
        let run = |resume| {
            execute_delivery(
                Request {
                    project_root: &fixture.project,
                    manifest: PROJECT.as_bytes(),
                    player: &fixture.player,
                    mode: fixture.export(verify),
                },
                NvidiaExport::default(),
                Delivery {
                    profile: Some(profile),
                    resume,
                    ..Delivery::default()
                },
                |_| Ok(()),
            )
        };
        let original = run(false)?;
        assert_eq!(original.checked_player, verify);
        let player = original.player.as_ref().unwrap();
        let permissions = fs::metadata(player)?.permissions();
        let mut without_execute = permissions.clone();
        without_execute.set_mode(permissions.mode() & !0o111);
        fs::set_permissions(player, without_execute)?;
        let error = run(true).unwrap_err().to_string();
        assert!(
            error.contains("is no longer executable"),
            "{profile}: {error}"
        );
        assert!(error.contains("Restore its execute permissions"), "{error}");

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            fs::set_permissions(player, fs::Permissions::from_mode(0o601))?;
            let launch = std::process::Command::new(player)
                .arg("--check-project")
                .output();
            let readiness = PlayerHeader::inspect_for_target(player, Target::CurrentHost);
            match launch {
                Ok(launched) => {
                    assert!(launched.status.success());
                    assert_eq!(readiness?, PlayerHeader::ShellLauncher);
                    assert!(run(true)?.evidence.resumed);
                }
                Err(error) => {
                    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
                    assert!(
                        format!("{:#}", readiness.unwrap_err())
                            .contains("needs executable permission")
                    );
                    let error = run(true).unwrap_err().to_string();
                    assert!(
                        error.contains("is no longer executable"),
                        "{profile}: {error}"
                    );
                }
            }
        }

        fs::set_permissions(player, permissions)?;
        let reused = run(true)?;
        assert_eq!(reused.checked_player, verify);
        assert!(reused.evidence.resumed);
        assert_eq!(original.evidence.content, reused.evidence.content);
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn export_executable_access_rejects_replaced_path() -> Result<()> {
    let fixture = Fixture::new()?;
    let opened = File::open(&fixture.player)?;
    zeph_fs::check_executable_access(&opened, &fixture.player)?;
    let parked = fixture.root.path().join("parked player");
    fs::rename(&fixture.player, &parked)?;
    fs::copy(&parked, &fixture.player)?;
    let replacement = File::open(&fixture.player)?;
    zeph_fs::check_executable_access(&replacement, &fixture.player)?;

    let error = zeph_fs::check_executable_access(&opened, &fixture.player).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no longer names the opened file")
    );
    Ok(())
}

impl Fixture {
    fn run(
        &self,
        manifest: &[u8],
        mode: Mode<'_>,
        report: impl FnMut(Progress) -> Result<()>,
    ) -> Result<Receipt> {
        execute(
            Request {
                project_root: &self.project,
                manifest,
                player: &self.player,
                mode,
            },
            report,
        )
    }

    fn export(&self, verify: bool) -> Mode<'_> {
        Mode::Export {
            output: &self.output,
            verify,
        }
    }

    fn replace(&self) -> Mode<'_> {
        Mode::Replace {
            output: &self.output,
            verify: false,
        }
    }
}

#[test]
fn unavailable_nvidia_export_never_replaces_a_working_package() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let selected = PROJECT.replace(
        "\"default_scene\": \"beacon\",",
        "\"default_scene\": \"beacon\", \"project_id\": \"47e483b9-cded-4bec-aebc-0dfc5c00eca4\", \"nvidia\": {\"version\": \"2.14.16\"},",
    );
    let run = |policy, mode| {
        execute_with_nvidia(
            Request {
                project_root: &fixture.project,
                manifest: selected.as_bytes(),
                player: &fixture.player,
                mode,
            },
            NvidiaExport {
                policy,
                cache: Some(&fixture.project.join("absent-runtime")),
            },
            |_| Ok(()),
        )
    };
    let optional = run(
        zeph_streamline::ExportPolicy::IfAvailable,
        fixture.export(false),
    )?;
    assert!(matches!(optional.nvidia, NvidiaReceipt::Unavailable { .. }));
    assert!(!fixture.output.join("streamline").exists());
    let saved_player = fs::read(optional.player.unwrap())?;
    let saved_manifest = fs::read(fixture.output.join(MANIFEST))?;
    let error = run(zeph_streamline::ExportPolicy::Require, fixture.replace()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Required NVIDIA runtime is unavailable")
    );
    assert_eq!(
        fs::read(fixture.output.join(Target::CurrentHost.player_name()))?,
        saved_player
    );
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, saved_manifest);
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn explicit_replacement_keeps_the_complete_previous_package() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let original = fixture.run(PROJECT.as_bytes(), fixture.export(false), |_| Ok(()))?;
    assert_eq!(original.previous_output, None);
    fs::write(fixture.output.join("saved-setting"), b"user state")?;
    let next = PROJECT.replace("Export fixture", "Second build");
    let receipt = fixture.run(next.as_bytes(), fixture.replace(), |event| {
        if event.phase == Phase::Install {
            assert_eq!(fs::read(fixture.output.join(MANIFEST))?, PROJECT.as_bytes());
        }
        Ok(())
    })?;
    assert_eq!(receipt.output, original.output);
    assert_eq!(receipt.player, original.player);
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, next.as_bytes());
    assert!(!fixture.output.join("saved-setting").exists());
    let backup = receipt
        .previous_output
        .context("missing previous package path")?;
    assert_eq!(fs::read(backup.join(MANIFEST))?, PROJECT.as_bytes());
    assert_eq!(fs::read(backup.join("saved-setting"))?, b"user state");
    assert_eq!(Project::load(&backup)?.title, "Export fixture");
    assert_eq!(Project::load(&fixture.output)?.title, "Second build");
    Ok(())
}

#[test]
fn replacement_rejection_preserves_the_current_package_and_removes_staging() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    assert!(
        fixture
            .run(PROJECT.as_bytes(), fixture.replace(), |_| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("no existing package")
    );
    fixture.run(PROJECT.as_bytes(), fixture.export(false), |_| Ok(()))?;
    let next = PROJECT.replace("Export fixture", "Staged build");
    let other = PROJECT.replace("Export fixture", "Concurrent build");
    assert!(
        fixture
            .run(next.as_bytes(), fixture.replace(), |progress| {
                ensure!(
                    progress.phase != Phase::Install,
                    "cancel before replacement"
                );
                Ok(())
            })
            .unwrap_err()
            .to_string()
            .contains("cancel before replacement")
    );
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, PROJECT.as_bytes());
    assert!(
        fixture
            .run(next.as_bytes(), fixture.replace(), |progress| {
                if progress.phase == Phase::Install {
                    fs::write(fixture.output.join(MANIFEST), other.as_bytes())?;
                }
                Ok(())
            })
            .unwrap_err()
            .to_string()
            .contains("changed while staging")
    );
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, other.as_bytes());
    let parent = fixture.output.parent().unwrap();
    assert!(
        fs::read_dir(parent)?
            .filter_map(|entry| entry.ok())
            .all(|entry| !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".zeph-pack-"))
    );
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn failed_exchange_restores_the_original_directory() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let output = root.join("output");
    let scratch = root.join("spare");
    fs::create_dir(&output)?;
    fs::write(output.join("marker"), b"keep")?;
    assert!(zeph_fs::exchange_directories(&root.join("missing"), &output, &scratch).is_err());
    assert_eq!(fs::read(output.join("marker"))?, b"keep");
    assert!(!scratch.exists());
    Ok(())
}

#[test]
fn supplied_manifest_is_validated_staged_and_hashed_as_exact_bytes() -> Result<()> {
    let fixture = Fixture::new()?;
    let manifest = PROJECT.replace("Export fixture", "Snapshot fixture");
    let asset = mesh("mesh/beacon", &[], 1.0)?;
    fixture.write_asset("mesh/beacon", &asset)?;
    let mut progress = Vec::new();
    let receipt = fixture.run(manifest.as_bytes(), fixture.export(false), |event| {
        if event.phase == Phase::Prepare {
            fs::write(fixture.project.join(MANIFEST), b"invalid replacement")?;
        }
        progress.push(event);
        Ok(())
    })?;

    let output = fixture.output.canonicalize()?;
    assert_eq!(receipt.output.as_deref(), Some(output.as_path()));
    assert_eq!(
        receipt.player,
        Some(output.join(format!("zeph-player{}", std::env::consts::EXE_SUFFIX)))
    );
    assert_eq!(receipt.files, 4);
    assert_eq!(
        receipt.bytes,
        (manifest.len() + asset.len() + zeph_render::FONT_NOTICES.len() + 12) as u64
    );
    assert_eq!(
        receipt.manifest_hash,
        blake3::hash(manifest.as_bytes()).to_hex().as_str()
    );
    assert!(!receipt.checked_player);
    assert_eq!(fs::read(output.join(MANIFEST))?, manifest.as_bytes());
    assert_eq!(
        fs::read_to_string(output.join("Font Notices.txt"))?,
        zeph_render::FONT_NOTICES
    );
    assert_eq!(Project::load(&output)?.title, "Snapshot fixture");
    assert_eq!(
        fs::read(fixture.project.join(MANIFEST))?,
        b"invalid replacement"
    );
    assert_eq!(progress.first().unwrap().phase, Phase::Prepare);
    assert_eq!(
        progress
            .iter()
            .filter(|event| event.phase == Phase::Install)
            .count(),
        1
    );
    assert_eq!(
        *progress.last().unwrap(),
        Progress {
            phase: Phase::Install,
            completed_files: receipt.files,
            staged_bytes: receipt.bytes
        }
    );
    assert!(progress.windows(2).all(|pair| {
        pair[1].completed_files >= pair[0].completed_files
            && (pair[0].staged_bytes..=pair[0].staged_bytes + COPY_CHUNK as u64)
                .contains(&pair[1].staged_bytes)
    }));
    Ok(())
}

#[test]
fn preflight_checks_runtime_closure_without_creating_a_package_or_running_the_player() -> Result<()>
{
    let fixture = Fixture::new()?;
    let helper = mesh("mesh/helper", &[], 1.0)?;
    let beacon = mesh(
        "mesh/beacon",
        &[dependency(&helper, DependencyKind::Asset)?],
        1.0,
    )?;
    fixture.write_asset("mesh/beacon", &beacon)?;
    let run = || {
        fixture.run(PROJECT.as_bytes(), Mode::Preflight, |event| {
            assert!(!matches!(event.phase, Phase::Verify | Phase::Install));
            Ok(())
        })
    };

    let error = run().unwrap_err();
    assert!(format!("{error:#}").contains("helper.zasset"));
    fixture.write_asset("mesh/helper", &mesh("mesh/helper", &[], 2.0)?)?;
    assert!(
        run()
            .unwrap_err()
            .to_string()
            .contains("stale dependency hash")
    );
    fixture.write_asset("mesh/helper", &helper)?;
    let receipt = run()?;
    assert_eq!(receipt.output, None);
    assert_eq!(receipt.player, None);
    assert!(!receipt.checked_player);
    assert_eq!(receipt.files, 5);
    assert_eq!(
        receipt.bytes,
        (PROJECT.len() + helper.len() + beacon.len() + zeph_render::FONT_NOTICES.len() + 12) as u64
    );
    assert_eq!(
        fs::read(fixture.project.join(MANIFEST))?,
        PROJECT.as_bytes()
    );
    assert_eq!(
        fs::read(fixture.project.join("assets/mesh/helper.zasset"))?,
        helper
    );
    fixture.assert_absent()?;
    let exported = fixture.run(PROJECT.as_bytes(), fixture.export(false), |_| Ok(()))?;
    assert_eq!(exported.files, receipt.files);
    assert_eq!(exported.bytes, receipt.bytes);
    assert_eq!(exported.manifest_hash, receipt.manifest_hash);
    Ok(())
}

#[test]
fn preflight_checks_standalone_scene_constraints_after_staging_dependencies() -> Result<()> {
    let fixture = Fixture::new()?;
    let id = "mesh/piece";
    fixture.write_asset(id, &mesh_with_triangles(id, &[], 1.0, 677)?)?;
    let streamed = streamed_entity_project();
    let error = fixture
        .run(streamed.as_bytes(), Mode::Preflight, |_| Ok(()))
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("entity scene exceeds the vertex submission limit"),
        "{error:#}"
    );
    let receipt = fixture.run(ENTITY_PROJECT.as_bytes(), Mode::Preflight, |_| Ok(()))?;
    assert!(receipt.output.is_none());
    fixture.assert_absent()
}

#[test]
fn cancellation_during_player_copy_or_at_install_removes_the_stage() -> Result<()> {
    let fixture = Fixture::new()?;
    let asset = mesh("mesh/beacon", &[], 1.0)?;
    fixture.write_asset("mesh/beacon", &asset)?;
    fs::write(&fixture.player, vec![0; 3 * COPY_CHUNK])?;
    let writable = fs::metadata(&fixture.player)?.permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    let bytes_without_player = (PROJECT.len() + asset.len()) as u64;
    for stop in [Phase::Stage, Phase::Install] {
        fs::set_permissions(&fixture.player, read_only.clone())?;
        let result = fixture.run(PROJECT.as_bytes(), fixture.export(false), |event| {
            if event.phase == stop && event.staged_bytes > bytes_without_player {
                if stop == Phase::Stage {
                    assert_eq!(event.completed_files, 2);
                    assert!(event.staged_bytes <= bytes_without_player + COPY_CHUNK as u64);
                }
                bail!("cancel export");
            }
            Ok(())
        });
        fs::set_permissions(&fixture.player, writable.clone())?;
        let error = result.unwrap_err();
        assert!(format!("{error:#}").contains("cancel export"));
        fixture.assert_absent()?;
    }
    Ok(())
}

#[test]
fn a_directory_created_at_the_install_cutoff_survives_the_export_attempt() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let mut installs = 0;
    let error = fixture
        .run(PROJECT.as_bytes(), fixture.export(false), |event| {
            if event.phase == Phase::Install {
                installs += 1;
                fs::create_dir(&fixture.output)?;
            }
            Ok(())
        })
        .unwrap_err();
    assert_eq!(installs, 1);
    assert!(error.to_string().contains("install package"));
    assert!(names(&fixture.output)?.is_empty());
    assert_eq!(
        names(fixture.root.path())?,
        ["player input", "project input", "standalone output"]
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn checked_player_is_run_from_an_independent_directory_and_failed_checks_keep_diagnostics()
-> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let independent = r#"
[ "$#" -eq 1 ] && [ "$1" = "--check-project" ] &&
[ ! -e project.json ] && [ -f "${0%/*}/project.json" ] || exit 29
"#;
    fs::write(
        &fixture.player,
        format!(
            "#!/bin/sh\n{independent}\nprintf 'known check failure {} tail' >&2\nexit 31\n",
            "x".repeat(9000)
        ),
    )?;
    let error = fixture
        .run(PROJECT.as_bytes(), fixture.export(true), |_| Ok(()))
        .unwrap_err();
    let diagnostic = format!("{error:#}");
    assert!(diagnostic.contains("31"), "{diagnostic}");
    assert!(diagnostic.contains("known check failure"));
    assert!(diagnostic.contains("diagnostics truncated"));
    assert!(!diagnostic.contains("tail"));
    fixture.assert_absent()?;

    fs::write(&fixture.player, format!("#!/bin/sh\n{independent}\n"))?;
    let error = fixture
        .run(PROJECT.as_bytes(), fixture.export(true), |_| Ok(()))
        .unwrap_err();
    assert!(error.to_string().contains("did not report completion"));
    fixture.assert_absent()?;

    fs::write(
        &fixture.player,
        format!("#!/bin/sh\n{independent}\n{CHECKED_FIXTURE_REPORT}\n"),
    )?;
    let receipt = fixture.run(PROJECT.as_bytes(), fixture.export(true), |_| Ok(()))?;
    assert!(receipt.checked_player);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_successful_player_check_cannot_install_changes_to_the_staged_package() -> Result<()> {
    let fixture = Fixture::new()?;
    let asset = mesh("mesh/beacon", &[], 1.0)?;
    fixture.write_asset("mesh/beacon", &asset)?;
    let player = format!("#!/bin/sh\n{CHECKED_FIXTURE_REPORT}\n");
    fs::write(&fixture.player, &player)?;
    let original = fixture.run(PROJECT.as_bytes(), fixture.export(true), |_| Ok(()))?;
    let output = fixture.root.path().join("rejected output");

    for (mutation, diagnostic) in [
        (
            r#"printf 'extra' > "$root/extra""#,
            "added package entry extra",
        ),
        (r#"mkdir "$root/empty""#, "added package entry empty"),
        (
            r#"rm "$root/project.json""#,
            "removed package entry project.json",
        ),
        (
            r#"printf ' ' | dd of="$root/project.json" bs=1 count=1 conv=notrunc 2>/dev/null"#,
            "changed package entry project.json",
        ),
        (r#"chmod a-x "$0""#, "changed package entry zeph-player"),
        (
            r#"rm "$root/project.json"; ln -s assets/mesh/beacon.zasset "$root/project.json""#,
            "must be a regular file or directory",
        ),
    ] {
        fs::write(
            &fixture.player,
            format!("#!/bin/sh\nset -eu\nroot=${{0%/*}}\n{mutation}\n{CHECKED_FIXTURE_REPORT}\n"),
        )?;
        let error = fixture
            .run(
                PROJECT.as_bytes(),
                Mode::Export {
                    output: &output,
                    verify: true,
                },
                |event| {
                    assert_ne!(event.phase, Phase::Install);
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(
            format!("{error:#}").contains(diagnostic),
            "{mutation}: {error:#}"
        );
        assert_eq!(
            names(fixture.root.path())?,
            ["player input", "project input", "standalone output"]
        );
        assert_eq!(fs::read(fixture.output.join(MANIFEST))?, PROJECT.as_bytes());
        assert_eq!(
            fs::read(fixture.output.join("assets/mesh/beacon.zasset"))?,
            asset
        );
        assert_eq!(
            fs::read(original.player.as_ref().unwrap())?,
            player.as_bytes()
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn cancellation_during_verification_stops_and_reaps_the_staged_player() -> Result<()> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    let fixture = Fixture::new()?;
    fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[], 1.0)?)?;
    let marker = fixture.root.path().join("verification pid");
    let quoted = marker
        .to_str()
        .context("test marker path must be UTF-8")?
        .replace('\'', "'\"'\"'");
    fs::write(
        &fixture.player,
        format!("#!/bin/sh\nprintf '%s' \"$$\" > '{quoted}'\nwhile :; do :; done\n"),
    )?;
    let started = Instant::now();
    let mut pid = None;
    let error = fixture
        .run(PROJECT.as_bytes(), fixture.export(true), |event| {
            if event.phase == Phase::Verify {
                if let Ok(value) = fs::read_to_string(&marker)
                    && let Ok(value) = value.parse::<u32>()
                {
                    pid = Some(value);
                    bail!("cancel running verification");
                }
                ensure!(
                    started.elapsed() < Duration::from_secs(5),
                    "staged player did not start"
                );
            }
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "cancel running verification");
    let pid = pid.context("staged player did not write its PID")?;
    assert!(
        !Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success()
    );
    assert_eq!(
        names(fixture.root.path())?,
        ["player input", "project input", "verification pid"]
    );
    Ok(())
}
