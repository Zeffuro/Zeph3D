use std::time::{Duration, Instant};

use eframe::egui;

use super::*;
use crate::editor::exporter::{
    Request,
    presets::Preset,
    readiness::{Check, Report, Verification, write_player_fixture},
};

fn wait_for(mut done: impl FnMut() -> bool) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(8);
    while !done() {
        ensure!(Instant::now() < until, "The export worker did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn wait_for_batch(exporter: &mut Exporter) -> Result<()> {
    wait_for(|| {
        exporter.poll();
        !exporter.is_busy()
    })
}

#[cfg(windows)]
#[test]
fn export_output_directory_resolves_existing_windows_batch_root() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    let output = root.join("delivery");
    fs::create_dir(&output)?;
    assert_eq!(
        output_path(root, Path::new("DELIVERY"))?,
        output.canonicalize()?
    );
    Ok(())
}

#[test]
fn batch_export_readiness_rejects_a_file_as_output_parent() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    let parent = root.join("destination");
    fs::create_dir(&parent)?;
    write_player_fixture(
        &root.join("player"),
        Target::CurrentHost,
        cfg!(target_arch = "aarch64"),
    )?;
    let preset = Preset {
        player: "player".into(),
        output: "destination/builds".into(),
        ..Preset::default()
    };
    let inspect = || {
        Report::inspect(
            root,
            &preset,
            false,
            false,
            false,
            true,
            Verification::Header,
        )
    };
    assert!(inspect().can_export());

    fs::remove_dir(&parent)?;
    fs::write(&parent, b"existing file")?;
    let report = inspect();
    assert!(report.can_validate());
    assert!(!report.can_export());
    assert!(matches!(report.destination, Check::Blocked(message)
        if message.contains("must be a directory") && message.contains(&*parent.to_string_lossy())));
    Ok(())
}

fn export_panel(exporter: &mut Exporter, root: &Path) -> egui::FullOutput {
    egui::Context::default().run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(740.0, 1300.0),
            )),
            ..Default::default()
        },
        |ui| {
            exporter.show(ui, true, Some(root), &Default::default(), false);
        },
    )
}

fn panel_text(rendered: &egui::FullOutput) -> Vec<&str> {
    rendered
        .shapes
        .iter()
        .filter_map(|row| match &row.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect()
}

#[test]
fn latest_package_prefers_local_success_only_inside_the_current_batch() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    fs::create_dir(root.join("assets"))?;
    let source = root.join("project.json");
    let manifest = br#"{"version":1,"title":"Project","default_scene":"level",
      "scenes":[{"id":"level","title":"Level","background":[0,0,0],
       "geometry":{"type":"entities","entities":[]}}]}"#;
    fs::write(&source, manifest)?;
    let foreign = [Target::Windows, Target::Linux, Target::Macos]
        .into_iter()
        .find(|target| !target.package_target().local())
        .unwrap();
    let local_player = root.join("local-player");
    let other_player = root.join("foreign-player");
    write_player_fixture(
        &local_player,
        Target::CurrentHost,
        cfg!(target_arch = "aarch64"),
    )?;
    write_player_fixture(&other_player, foreign, false)?;
    let digest = blake3::hash(&fs::read(&other_player)?).to_hex().to_string();

    let mut exporter = Exporter::default();
    for (revision, local_ok, foreign_ok, reverse, expected_revision) in [
        (1, true, true, false, 1),
        (2, false, false, true, 1),
        (3, false, true, false, 3),
        (4, true, true, true, 4),
        (5, false, true, true, 5),
    ] {
        let local = TargetArtifact {
            target: Target::CurrentHost,
            player: if local_ok {
                local_player.clone()
            } else {
                root.join("missing")
            }
            .display()
            .to_string(),
            player_blake3: None,
            nvidia: ExportPolicy::Omit,
        };
        let other = TargetArtifact {
            target: foreign,
            player: other_player.display().to_string(),
            player_blake3: foreign_ok.then(|| digest.clone()),
            nvidia: ExportPolicy::Omit,
        };
        let targets = if reverse {
            vec![other, local]
        } else {
            vec![local, other]
        };
        exporter.start_batch(
            source.clone(),
            manifest.to_vec(),
            revision,
            BatchRequest {
                output: root.join(revision.to_string()),
                profile: Profile::Standalone,
                replace: false,
                resume: false,
                targets,
            },
        )?;
        wait_for_batch(&mut exporter)?;
        let batch = exporter.batch.as_ref().unwrap();
        let succeeded = usize::from(local_ok) + usize::from(foreign_ok);
        assert_eq!(
            batch.summary(),
            Summary {
                succeeded,
                failed: 2 - succeeded,
                ..Summary::default()
            }
        );
        let latest = exporter.package.as_ref().unwrap();
        let expect_local = local_ok || !foreign_ok;
        let target = if expect_local {
            Target::CurrentHost
        } else {
            foreign
        };
        assert_eq!(latest.snapshot.revision, expected_revision);
        assert_eq!(latest.snapshot.target, target);
        let output = root
            .join(expected_revision.to_string())
            .join(target.package_target().directory());
        assert_eq!(
            latest.receipt.output.as_ref().unwrap().canonicalize()?,
            output.canonicalize()?
        );
        assert!(output.join(".zeph-export-receipt.json").is_file());
        let rendered = export_panel(&mut exporter, root);
        let text = panel_text(&rendered);
        assert!(text.contains(&"Latest package"), "{text:?}");
        assert_eq!(
            text.iter()
                .filter(|label| **label == "Receipt details")
                .count(),
            succeeded.max(1),
            "Each available receipt should appear once, revision {revision}"
        );
        assert_eq!(text.contains(&"Run package"), expect_local);
        assert_eq!(
            text.iter()
                .filter(|label| **label == "Assembly receipt BLAKE3")
                .count(),
            usize::from(foreign_ok)
        );
        if expect_local {
            assert!(exporter.package_to_launch()?.evidence.target.local());
        } else {
            assert!(
                exporter
                    .package_to_launch()
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("requires a native runner")
            );
        }
    }
    Ok(())
}

#[test]
fn sequential_batch_keeps_a_successful_package_when_the_next_target_fails() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    let source = root.join("project.json");
    let assets = root.join("assets");
    fs::create_dir(&assets)?;
    let manifest = br#"{"version":1,"title":"Project","default_scene":"level",
      "scenes":[{"id":"level","title":"Level","background":[0,0,0],
       "geometry":{"type":"entities","entities":[]}}]}"#
        .to_vec();
    fs::write(&source, &manifest)?;
    let player = root.join("local-player");
    super::super::readiness::write_player_fixture(&player, Target::CurrentHost, false)?;
    let foreign = [Target::Windows, Target::Linux, Target::Macos]
        .into_iter()
        .find(|target| !target.package_target().local())
        .unwrap();
    for failed_first in [false, true] {
        let output = root.join(if failed_first {
            "failed-first"
        } else {
            "passed-first"
        });
        let mut targets = vec![
            TargetArtifact {
                target: Target::CurrentHost,
                player: player.display().to_string(),
                player_blake3: None,
                nvidia: ExportPolicy::Omit,
            },
            TargetArtifact {
                target: foreign,
                player: String::new(),
                player_blake3: None,
                nvidia: ExportPolicy::Omit,
            },
        ];
        if failed_first {
            targets.reverse();
        }
        let mut exporter = Exporter::default();
        exporter.start_batch(
            source.clone(),
            manifest.clone(),
            0,
            BatchRequest {
                output: output.clone(),
                profile: Profile::Standalone,
                replace: false,
                resume: false,
                targets,
            },
        )?;
        wait_for_batch(&mut exporter)?;
        let batch = exporter.batch.as_ref().unwrap();
        assert_eq!(batch.outcomes.len(), 2);
        assert!(matches!(
            batch.outcomes[usize::from(failed_first)].status,
            Status::Succeeded
        ));
        assert!(matches!(
            batch.outcomes[usize::from(!failed_first)].status,
            Status::Failed
        ));
        assert_eq!(
            batch.inspect().summary,
            Summary {
                succeeded: 1,
                failed: 1,
                ..Summary::default()
            }
        );
        let successful = output.join(Target::CurrentHost.package_target().directory());
        assert!(successful.join(".zeph-export-receipt.json").is_file());
        assert!(!output.join(foreign.package_target().directory()).exists());
        assert!(
            exporter
                .package
                .as_ref()
                .unwrap()
                .receipt
                .evidence
                .target
                .local()
        );
        let rendered = export_panel(&mut exporter, root);
        let text = panel_text(&rendered);
        assert!(
            text.contains(&"Batch finished with failures (1 succeeded, 1 failed)"),
            "{text:?}"
        );
        assert!(text.contains(&"Last batch"), "{text:?}");
        assert!(
            !text.iter().any(|label| label.starts_with("Last export")),
            "{text:?}"
        );
        assert!(!text.contains(&"Export complete"), "{text:?}");
    }
    Ok(())
}

#[test]
fn cancelled_batch_records_targets_that_never_started() -> Result<()> {
    let project = tempfile::tempdir()?;
    let choices = [Target::Windows, Target::Linux, Target::Macos];
    let mut batch = Batch::new(
        project.path().join("project.json"),
        Vec::new(),
        4,
        BatchRequest {
            output: project.path().join("builds"),
            profile: Profile::Checked,
            replace: false,
            resume: false,
            targets: choices
                .into_iter()
                .map(|target| TargetArtifact {
                    target,
                    player: String::new(),
                    player_blake3: None,
                    nvidia: ExportPolicy::Omit,
                })
                .collect(),
        },
    )?;
    let (snapshot, _) = batch.pending.pop_front().unwrap();
    batch.record_outcome(Outcome {
        snapshot,
        status: Status::Cancelled,
        receipt: None,
        error: None,
    });
    let inspection = batch.inspect();
    assert_eq!(inspection.pending, 0);
    assert_eq!(
        inspection
            .skipped
            .iter()
            .map(|snapshot| snapshot.target)
            .collect::<Vec<_>>(),
        choices[1..]
    );
    assert_eq!(
        inspection.summary,
        Summary {
            cancelled: 1,
            skipped: 2,
            ..Summary::default()
        }
    );
    Ok(())
}

#[test]
fn sequential_batch_detects_changed_selected_content_before_install() -> Result<()> {
    let manifest = br#"{"version":1,"title":"Project","default_scene":"level",
      "scenes":[{"id":"level","title":"Level","background":[0,0,0],
       "geometry":{"type":"entities","entities":[{"id":"actor","name":"Actor","components":[
         {"type":"zeph/luau-script","version":1,"required":false,"fields":{"source":"script/selected"}}
       ]}]}}]}"#;
    const SELECTED: &str = "assets/script/selected.luau";
    for (resume, reuse_foreign, changed_input) in [
        (false, false, true),
        (true, false, true),
        (true, true, true),
        (false, false, false),
    ] {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let source = root.join("project.json");
        let output = root.join("builds");
        fs::create_dir(&output)?;
        fs::create_dir_all(root.join("assets/script"))?;
        fs::write(&source, manifest)?;
        fs::write(root.join(SELECTED), b"return 1\n")?;
        let local = root.join("local-player");
        let foreign = [Target::Windows, Target::Linux, Target::Macos]
            .into_iter()
            .find(|target| !target.package_target().local())
            .unwrap();
        let foreign_player = root.join("foreign-player");
        write_player_fixture(&local, Target::CurrentHost, cfg!(target_arch = "aarch64"))?;
        write_player_fixture(&foreign_player, foreign, false)?;
        let foreign_hash = blake3::hash(&fs::read(&foreign_player)?)
            .to_hex()
            .to_string();
        let local_output = output.join(Target::CurrentHost.package_target().directory());
        let foreign_output = output.join(foreign.package_target().directory());
        let mut exporter = Exporter::default();
        for (reuse, target, player, hash, package) in [
            (resume, Target::CurrentHost, &local, None, &local_output),
            (
                reuse_foreign,
                foreign,
                &foreign_player,
                Some(&foreign_hash),
                &foreign_output,
            ),
        ] {
            if !reuse {
                continue;
            }
            exporter.start(
                source.clone(),
                manifest.to_vec(),
                0,
                Request {
                    player: player.clone(),
                    target,
                    player_blake3: hash.cloned(),
                    nvidia: ExportPolicy::Omit,
                    resume: false,
                    mode: Mode::Export {
                        output: package.clone(),
                        profile: Profile::Standalone,
                        replace: false,
                    },
                },
            )?;
            wait_for_batch(&mut exporter)?;
        }
        let foreign_receipt = foreign_output.join(".zeph-export-receipt.json");
        let preserved_foreign_receipt = reuse_foreign
            .then(|| fs::read(&foreign_receipt))
            .transpose()?;
        exporter.start_batch(
            source.clone(),
            manifest.to_vec(),
            0,
            BatchRequest {
                output,
                profile: Profile::Standalone,
                replace: false,
                resume,
                targets: vec![
                    TargetArtifact {
                        target: Target::CurrentHost,
                        player: local.display().to_string(),
                        player_blake3: None,
                        nvidia: ExportPolicy::Omit,
                    },
                    TargetArtifact {
                        target: foreign,
                        player: foreign_player.display().to_string(),
                        player_blake3: Some(foreign_hash),
                        nvidia: ExportPolicy::Omit,
                    },
                ],
            },
        )?;
        wait_for(|| exporter.job.as_ref().is_some_and(Job::is_finished))?;
        let first_receipt = local_output.join(".zeph-export-receipt.json");
        if !first_receipt.is_file() {
            wait_for_batch(&mut exporter)?;
            let first = &exporter.batch.as_ref().unwrap().outcomes[0];
            anyhow::bail!("First export produced no receipt: {:?}", first.error);
        }
        let preserved_receipt = fs::read(&first_receipt)?;
        assert_eq!(fs::read(local_output.join(SELECTED))?, b"return 1\n");
        let changed = if changed_input {
            SELECTED
        } else {
            "assets/script/unrelated.luau"
        };
        fs::write(root.join(changed), b"return 2\n")?;
        wait_for_batch(&mut exporter)?;
        let outcomes = &exporter.batch.as_ref().unwrap().outcomes;
        assert!(matches!(outcomes[0].status, Status::Succeeded));
        assert_eq!(
            outcomes[0].receipt.as_ref().unwrap().evidence.resumed,
            resume
        );
        assert_eq!(fs::read(first_receipt)?, preserved_receipt);
        assert_eq!(fs::read(local_output.join(SELECTED))?, b"return 1\n");
        if changed_input {
            assert!(matches!(outcomes[1].status, Status::Failed));
            let error = outcomes[1].error.as_deref().unwrap();
            assert!(
                error.contains(&format!(
                    "Project export input {SELECTED} changed during this batch"
                )),
                "{error}"
            );
            if let Some(preserved) = preserved_foreign_receipt {
                assert_eq!(fs::read(foreign_receipt)?, preserved);
                assert_eq!(fs::read(foreign_output.join(SELECTED))?, b"return 1\n");
            } else {
                assert!(!foreign_output.exists());
            }
        } else {
            assert!(
                matches!(outcomes[1].status, Status::Succeeded),
                "{:?}",
                outcomes[1].error
            );
            assert_eq!(fs::read(foreign_output.join(SELECTED))?, b"return 1\n");
        }
    }
    Ok(())
}
