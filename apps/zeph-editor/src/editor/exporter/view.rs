use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use eframe::egui;
use zeph_pack::{Phase, Receipt, export::NativeReview};

use super::{
    Action, Exporter, LaunchRequest, Mode, Preset, Profile, Status, Target, job, player,
    readiness::Report,
};

mod form;

#[derive(Default)]
pub(super) struct Form {
    root: Option<PathBuf>,
    preset: Preset,
    preset_name: String,
    readiness: Option<Readiness>,
    replace: bool,
    resume: bool,
    scene: String,
    mute: bool,
}

struct Readiness {
    preset: Preset,
    replace: bool,
    resume: bool,
    nvidia_enabled: bool,
    reports: Vec<(Target, Report)>,
}

impl Form {
    pub(super) fn clear_readiness(&mut self) {
        self.readiness = None;
    }

    fn set_root(&mut self, root: Option<&Path>) {
        if self.root.as_deref() != root {
            *self = Self {
                root: root.map(Path::to_path_buf),
                ..Self::default()
            };
        }
    }

    fn apply_preset(&mut self, name: &str, preset: &Preset) {
        self.preset = preset.clone();
        self.preset_name = name.to_owned();
        self.replace = false;
        self.resume = false;
        self.readiness = None;
    }

    fn readiness(&self, nvidia_enabled: bool) -> Option<&[(Target, Report)]> {
        self.readiness
            .as_ref()
            .filter(|value| {
                value.preset == self.preset
                    && value.replace == self.replace
                    && value.resume == self.resume
                    && value.nvidia_enabled == nvidia_enabled
            })
            .map(|value| value.reports.as_slice())
    }
}

impl Exporter {
    #[cfg(windows)]
    pub fn browse_output(&mut self, root: &Path) -> anyhow::Result<()> {
        use anyhow::Context;

        self.form.set_root(Some(root));
        let text = self.form.preset.output.trim();
        let output = if text.is_empty() {
            root.join("export")
        } else {
            job::resolve_path(root, Path::new(text))?
        };
        let name = output.file_name().context("Enter a package folder name")?;
        let initial = output.parent().filter(|path| path.is_dir()).unwrap_or(root);
        if let Some(parent) = crate::platform::browse_export_parent(initial)? {
            let chosen = parent.join(name);
            self.form.preset.output = chosen
                .to_str()
                .context("The package path cannot be represented as text")?
                .to_owned();
            self.error = None;
        }
        Ok(())
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        available: bool,
        project_root: Option<&Path>,
        presets: &BTreeMap<String, Preset>,
        nvidia_enabled: bool,
    ) -> Option<Action> {
        self.form.set_root(project_root);
        egui::ScrollArea::vertical()
            .id_salt("export-panel")
            .show(ui, |ui| {
                if let Some(root) = project_root {
                    ui.weak(root.display().to_string());
                }
                let mut action = self.show_form(
                    ui,
                    available && !self.is_busy() && !self.checking_package(),
                    presets,
                    nvidia_enabled,
                );
                if let Some(job) = &self.job {
                    let state = job.inspect();
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(match state.state {
                            job::State::Cancelling => "Cancelling…",
                            job::State::Installing => "Installing package…",
                            job::State::Finishing => "Finishing…",
                            job::State::Running => state
                                .progress
                                .map_or("Preparing…", |progress| phase_label(progress.phase)),
                        });
                        if state.state == job::State::Running && ui.button("Cancel").clicked() {
                            action = Some(Action::Cancel);
                        }
                    });
                    match &state.snapshot.mode {
                        Mode::Preflight => {
                            ui.label("Dependency validation");
                        }
                        Mode::Export {
                            output, profile, ..
                        } => {
                            ui.label(format!(
                                "{} export to {}",
                                profile_label(profile),
                                output.display()
                            ));
                        }
                    }
                    show_source(ui, &state.snapshot.source, state.snapshot.revision);
                    if let Some(progress) = state.progress {
                        ui.weak(counts(progress.completed_files, progress.staged_bytes));
                    }
                }
                if self.batch.is_some() {
                    if let Some(batch_action) = self.show_batch(ui) {
                        action = Some(batch_action);
                    }
                } else {
                    self.show_outcome(ui);
                }
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if let Some(package) = &self.package {
                    ui.separator();
                    let target = package.snapshot.target;
                    ui.horizontal_wrapped(|ui| {
                        ui.strong("Latest package");
                        ui.label(if target.is_current() {
                            Target::host().label()
                        } else {
                            target.label()
                        });
                    });
                    if let Some(output) = &package.receipt.output {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Open package folder").clicked() {
                                action = Some(Action::OpenPackageFolder);
                            }
                            ui.add(egui::Label::new(output.display().to_string()).selectable(true));
                        });
                    }
                    show_source(ui, &package.snapshot.source, package.snapshot.revision);
                    let already_listed = self.batch.as_ref().is_some_and(|batch| {
                        batch.outcomes.iter().any(|outcome| {
                            outcome
                                .receipt
                                .as_ref()
                                .is_some_and(|receipt| receipt.output == package.receipt.output)
                        })
                    });
                    if !already_listed {
                        show_receipt(ui, &package.receipt);
                    }
                }
                if let Some(run_action) = self.show_player(ui) {
                    action = Some(run_action);
                }
                action
            })
            .inner
    }

    fn show_outcome(&self, ui: &mut egui::Ui) {
        if let Some(result) = &self.result {
            ui.separator();
            let job = match result.snapshot.mode {
                Mode::Export { .. } => "Last export",
                Mode::Preflight => "Last dependency check",
            };
            let target = match result.snapshot.target {
                Target::CurrentHost => Target::host(),
                explicit => explicit,
            };
            ui.strong(format!("{job} · {}", target.label()));
            match result.status {
                Status::Succeeded => match result.snapshot.mode {
                    Mode::Preflight => {
                        ui.label("Dependencies validated");
                        show_source(ui, &result.snapshot.source, result.snapshot.revision);
                        if let Some(receipt) = &result.receipt {
                            ui.weak(counts(receipt.files, receipt.bytes));
                        }
                    }
                    Mode::Export { .. } => {
                        ui.label(
                            if result.receipt.as_ref().is_some_and(|r| r.evidence.resumed) {
                                "Existing package reused"
                            } else {
                                "Package built"
                            },
                        );
                    }
                },
                Status::Cancelled => {
                    ui.label("Job cancelled");
                    show_source(ui, &result.snapshot.source, result.snapshot.revision);
                }
                Status::Failed => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        result.error.as_deref().unwrap_or("Export job failed"),
                    );
                    show_source(ui, &result.snapshot.source, result.snapshot.revision);
                }
            }
        }
    }

    fn show_batch(&self, ui: &mut egui::Ui) -> Option<Action> {
        let batch = self.batch.as_ref()?;
        if batch.outcomes.is_empty() {
            return None;
        }
        let mut action = None;
        ui.separator();
        let summary = batch.summary();
        if !self.is_busy() {
            ui.strong("Last batch");
        }
        let heading = if self.is_busy() {
            "Batch in progress"
        } else if summary.cancelled > 0 {
            "Batch cancelled"
        } else if summary.failed > 0 {
            "Batch finished with failures"
        } else {
            "Batch complete"
        };
        let counts = [
            (summary.succeeded, "succeeded"),
            (summary.failed, "failed"),
            (summary.cancelled, "cancelled"),
            (summary.skipped, "skipped"),
        ]
        .into_iter()
        .filter(|(count, _)| *count != 0)
        .map(|(count, label)| format!("{count} {label}"))
        .collect::<Vec<_>>()
        .join(", ");
        let status = format!("{heading} ({counts})");
        if summary.failed > 0 {
            ui.colored_label(ui.visuals().error_fg_color, status);
        } else {
            ui.label(status);
        }
        ui.heading("Target receipts");
        for outcome in &batch.outcomes {
            ui.push_id(outcome.snapshot.target.label(), |ui| {
                ui.strong(outcome.snapshot.target.label());
                if let Some(receipt) = &outcome.receipt {
                    show_receipt(ui, receipt);
                    if let Some(path) = &receipt.output
                        && ui.small_button("Open output folder").clicked()
                    {
                        action = Some(Action::OpenOutput(path.clone()));
                    }
                } else if let Some(error) = &outcome.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                } else if matches!(outcome.status, Status::Cancelled) {
                    ui.label("Cancelled");
                }
            });
        }
        for skipped in &batch.skipped {
            ui.push_id(skipped.target.label(), |ui| {
                ui.strong(skipped.target.label());
                ui.label("Skipped after cancellation");
            });
        }
        action
    }

    fn show_player(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        if let Some(launch) = &self.package_launch {
            return ui
                .horizontal_wrapped(|ui| {
                    ui.spinner();
                    if launch.request.is_some() {
                        ui.label("Verifying exported package…");
                        ui.button("Cancel package check")
                            .clicked()
                            .then_some(Action::StopPlayer)
                    } else {
                        ui.label("Cancelling package check…");
                        None
                    }
                })
                .inner;
        }
        let running = self.player_running();
        let launch_enabled = self.package.as_ref().and_then(|package| {
            (package.receipt.evidence.target.local() && !running)
                .then(|| !self.is_busy() || !package.receipt.checked_player)
        });
        self.form
            .show_player_actions(ui, launch_enabled, self.player.inspect())
    }
}

impl Form {
    fn show_player_actions(
        &mut self,
        ui: &mut egui::Ui,
        launch_enabled: Option<bool>,
        player: Option<&player::PlayerInspection>,
    ) -> Option<Action> {
        let action = launch_enabled.and_then(|enabled| self.show_launch_controls(ui, enabled));
        if let Some(player) = player {
            show_player_origin(ui, player);
            if matches!(
                player.state,
                player::State::Running | player::State::Stopping
            ) {
                return ui
                    .add_enabled(
                        player.state == player::State::Running,
                        egui::Button::new("Stop player"),
                    )
                    .clicked()
                    .then_some(Action::StopPlayer);
            }
        }
        action
    }

    fn show_launch_controls(&mut self, ui: &mut egui::Ui, can_run: bool) -> Option<Action> {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.scene)
                    .hint_text("Scene ID (optional)")
                    .desired_width(150.0),
            );
            ui.checkbox(&mut self.mute, "Mute");
            ui.add_enabled(can_run, egui::Button::new("Run package"))
                .on_disabled_hover_text("Wait for the export job to finish")
                .clicked()
                .then(|| {
                    ui.ctx().request_repaint();
                    let scene = self.scene.trim();
                    Action::Launch(LaunchRequest {
                        scene: (!scene.is_empty()).then(|| scene.to_owned()),
                        frames: None,
                        mute: self.mute,
                        ..Default::default()
                    })
                })
        })
        .inner
    }
}

fn show_player_origin(ui: &mut egui::Ui, player: &player::PlayerInspection) {
    let (kind, path) = match &player.project {
        Some(project) => ("project", project),
        None => ("package", &player.path),
    };
    let host = Target::host().label();
    ui.separator();
    ui.strong(match player.state {
        player::State::Running => format!("Running {kind} on {host}"),
        player::State::Stopping => format!("Stopping {kind} on {host}…"),
        player::State::Exited => format!("{host} {kind} player exited"),
        player::State::Stopped => format!("{host} {kind} player stopped"),
        player::State::Failed => format!("{host} {kind} player failed"),
    });
    ui.add(
        egui::Label::new(path.display().to_string())
            .selectable(true)
            .wrap(),
    );
    if let Some(error) = &player.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
}

fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Prepare => "Preparing…",
        Phase::Stage => "Staging files…",
        Phase::Validate => "Validating project…",
        Phase::Verify => "Checking standalone player…",
        Phase::Install => "Installing package…",
    }
}

fn profile_label(profile: &Profile) -> &'static str {
    match profile {
        Profile::Standalone => "Standalone",
        Profile::Checked => "Checked",
    }
}

fn show_source(ui: &mut egui::Ui, source: &Path, revision: u64) {
    ui.weak(format!("Source {}, revision {revision}", source.display()));
}

fn show_receipt(ui: &mut egui::Ui, receipt: &Receipt) {
    if receipt.nvidia != zeph_pack::NvidiaReceipt::Omitted {
        ui.label(receipt.nvidia.summary());
    }
    ui.weak(counts(receipt.files, receipt.bytes));
    match receipt.evidence.validation {
        zeph_pack::Validation::NativePlayerCheck => {
            ui.label("Standalone player check passed at export");
        }
        zeph_pack::Validation::Structural => {
            ui.label("Dependencies and package structure validated");
        }
        zeph_pack::Validation::RequiresNativeRunner => show_native_runner(ui, receipt),
    }
    if receipt.evidence.resumed {
        ui.label("Reused after matching profile, inputs and package hashes.");
    }
    if receipt.evidence.needs_executable_permission {
        ui.weak("Restore executable permission to zeph-player after transfer.");
    }
    if let Some(previous) = &receipt.previous_output {
        ui.label("Previous package");
        ui.label(previous.display().to_string());
    }
    ui.collapsing("Receipt details", |ui| {
        ui.label(format!("Manifest hash {}", receipt.manifest_hash));
        ui.label(format!("Player BLAKE3 {}", receipt.evidence.player_blake3));
        ui.label(format!(
            "Profile BLAKE3 {}",
            receipt.evidence.profile_blake3
        ));
        if let Some(player) = &receipt.player {
            ui.label(player.display().to_string());
        }
    });
}

fn show_native_runner(ui: &mut egui::Ui, receipt: &Receipt) {
    let runner = receipt.native_runner.as_deref();
    let review = runner.and_then(|runner| runner.review.as_ref());
    if let Some(NativeReview::Accepted(result)) = review {
        ui.label(format!(
            "Native player check reported by {} ({})",
            result.target.directory(),
            result.architecture
        ));
    } else {
        ui.label("Not run on target. Requires native runner to validate.");
        if let Some(NativeReview::Rejected(reason)) = review {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("Native check receipt rejected. {reason}"),
            );
        }
    }
    if let Some(runner) = runner {
        ui.label("Assembly receipt BLAKE3");
        ui.add(
            egui::Label::new(egui::RichText::new(runner.assembly_blake3.as_str()).monospace())
                .selectable(true),
        );
        if !matches!(review, Some(NativeReview::Accepted(_))) {
            ui.label("Run this command on the target host.");
            ui.monospace("zeph-pack check-native <package-directory> <assembly-receipt-blake3>");
            ui.label(
                "Save the JSON as UTF-8 in <package-directory-name>.native-check.json beside the original package directory. Export again with Reuse an identical package enabled.",
            );
        }
    }
}

fn counts(files: usize, bytes: u64) -> String {
    format!("{files} files, {bytes} bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_output_blocks_the_next_export_without_changing_the_previous_result()
    -> anyhow::Result<()> {
        use crate::editor::exporter::{Request, readiness::write_player_fixture};
        use std::{
            fs,
            time::{Duration, Instant},
        };

        let project = tempfile::tempdir()?;
        let root = project.path();
        let player = root.join("local-player");
        let output = root.join("delivery");
        let source = root.join("project.json");
        let manifest = br#"{"version":1,"title":"Project","default_scene":"level",
          "scenes":[{"id":"level","title":"Level","background":[0,0,0],
           "geometry":{"type":"entities","entities":[]}}]}"#;
        fs::create_dir(root.join("assets"))?;
        fs::write(&source, manifest)?;
        write_player_fixture(&player, Target::CurrentHost, cfg!(target_arch = "aarch64"))?;
        let mut exporter = Exporter::default();
        exporter.form.set_root(Some(root));
        exporter.form.preset.output = "delivery".into();
        exporter.form.preset.player = "local-player".into();
        exporter.start(
            source,
            manifest.to_vec(),
            1,
            Request {
                player,
                target: Target::CurrentHost,
                player_blake3: None,
                nvidia: zeph_streamline::ExportPolicy::Omit,
                resume: false,
                mode: Mode::Export {
                    output: output.clone(),
                    profile: Profile::Standalone,
                    replace: false,
                },
            },
        )?;
        let until = Instant::now() + Duration::from_secs(8);
        while exporter.is_busy() {
            anyhow::ensure!(Instant::now() < until, "Export timed out");
            std::thread::sleep(Duration::from_millis(10));
            exporter.poll();
        }
        let receipt = output.join(".zeph-export-receipt.json");
        let saved = fs::read(&receipt)?;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        for (next, blocked) in [("delivery", true), ("another", false)] {
            exporter.form.preset.output = next.into();
            let frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(540.0, 1500.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    assert!(
                        exporter
                            .show(ui, true, Some(root), &Default::default(), false)
                            .is_none()
                    );
                },
            );
            let tree = frame.platform_output.accesskit_update.unwrap();
            let has = |s: &str| {
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.value() == Some(s) || n.label() == Some(s))
            };
            assert!(has(&format!("Last export · {}", Target::host().label())));
            assert!(has("Package built") && has("Run package"));
            assert_eq!(has("Next export blocked"), blocked);
            assert!(tree.nodes.iter().any(|(_,n)| n.label()==Some("Export package") && n.is_disabled()==blocked));
            assert!(!exporter.form.replace);
            assert_eq!(fs::read(&receipt)?, saved);
        }
        Ok(())
    }

    fn player_labels(
        width: f32,
        launch_enabled: Option<bool>,
        player: &player::PlayerInspection,
    ) -> Vec<String> {
        let output = egui::Context::default().run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 420.0),
                )),
                ..Default::default()
            },
            |ui| {
                Form::default().show_player_actions(ui, launch_enabled, Some(player));
            },
        );
        output
            .shapes
            .iter()
            .filter_map(|row| match &row.shape {
                egui::Shape::Text(text) => {
                    assert!(text.pos.x + text.galley.size().x <= width + 1.0);
                    Some(text.galley.text().to_owned())
                }
                _ => None,
            })
            .collect()
    }

    fn previous_player(state: player::State) -> player::PlayerInspection {
        player::PlayerInspection {
            path: "exports/previous-local/zeph-player.exe".into(),
            pid: 1,
            state,
            project: None,
            exit_code: None,
            error: None,
        }
    }

    #[test]
    fn player_origin_identifies_the_launch_without_hover() {
        let host = Target::host().label();
        let mut player = previous_player(player::State::Running);
        let manifest = "source/another-project/project.zephproject";
        for (project, kind, expected) in [
            (None, "package", player.path.display().to_string()),
            (
                Some(PathBuf::from(manifest)),
                "project",
                manifest.to_owned(),
            ),
        ] {
            player.project = project;
            for width in [190.0, 720.0] {
                assert_eq!(
                    player_labels(width, None, &player),
                    [
                        format!("Running {kind} on {host}"),
                        expected.clone(),
                        "Stop player".to_owned()
                    ]
                );
            }
        }
    }

    #[test]
    fn launch_controls_stay_with_the_package_after_another_player_exits() {
        let mut player = previous_player(player::State::Exited);
        player.exit_code = Some(0);
        let labels = player_labels(720.0, Some(true), &player);
        let index = |name: &str| labels.iter().position(|label| label == name).unwrap();
        let history = format!("{} package player exited", Target::host().label());
        assert!(index("Run package") < index(&history));
        assert!(index(&history) < index(&player.path.display().to_string()));
        assert!(!labels.iter().any(|label| label == "Stop player"));

        player.state = player::State::Failed;
        player.exit_code = Some(1);
        player.error = Some("Previous launch failed".into());
        let labels = player_labels(190.0, None, &player);
        assert!(labels.iter().any(|label| label == "Previous launch failed"));
        assert!(
            !labels
                .iter()
                .any(|label| matches!(label.as_str(), "Run package" | "Stop player"))
        );
    }
}
