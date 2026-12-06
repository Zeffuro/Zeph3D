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
                let mut action =
                    self.show_form(ui, available && !self.is_busy(), presets, nvidia_enabled);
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
                self.show_outcome(ui);
                if let Some(batch_action) = self.show_batch(ui) {
                    action = Some(batch_action);
                }
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if let Some(package) = &self.package {
                    ui.separator();
                    ui.strong("Latest package");
                    if let Some(output) = &package.receipt.output {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Open package folder").clicked() {
                                action = Some(Action::OpenPackageFolder);
                            }
                            ui.add(egui::Label::new(output.display().to_string()).selectable(true));
                        });
                    }
                    show_source(ui, &package.snapshot.source, package.snapshot.revision);
                    show_receipt(ui, &package.receipt);
                    if package.receipt.evidence.target.local()
                        && let Some(run_action) = self.show_player(ui)
                    {
                        action = Some(run_action);
                    }
                }
                action
            })
            .inner
    }

    fn show_outcome(&self, ui: &mut egui::Ui) {
        if let Some(result) = &self.result {
            match result.status {
                Status::Succeeded => match result.snapshot.mode {
                    Mode::Preflight => {
                        ui.label(format!(
                            "Dependencies validated for {}",
                            result.snapshot.target.label()
                        ));
                        show_source(ui, &result.snapshot.source, result.snapshot.revision);
                        if let Some(receipt) = &result.receipt {
                            ui.weak(counts(receipt.files, receipt.bytes));
                        }
                    }
                    Mode::Export { .. } => {
                        ui.label("Export complete");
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
        action
    }

    fn show_player(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let running = self.player_running();
        let player = self.player.inspect();
        if let Some(player) = player {
            ui.label(match player.state {
                player::State::Running => "Player running",
                player::State::Stopping => "Stopping player…",
                player::State::Exited => "Player exited",
                player::State::Stopped => "Player stopped",
                player::State::Failed => "Player failed",
            })
            .on_hover_text(player.path.display().to_string());
            if let Some(error) = &player.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        }
        if running {
            let can_stop = player.is_some_and(|player| player.state != player::State::Stopping);
            return ui
                .add_enabled(can_stop, egui::Button::new("Stop player"))
                .clicked()
                .then_some(Action::StopPlayer);
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.form.scene)
                    .hint_text("Scene ID (optional)")
                    .desired_width(150.0),
            );
            ui.checkbox(&mut self.form.mute, "Mute");
            ui.button("Run package").clicked().then(|| {
                let scene = self.form.scene.trim();
                Action::Launch(LaunchRequest {
                    scene: (!scene.is_empty()).then(|| scene.to_owned()),
                    frames: None,
                    mute: self.form.mute,
                    ..Default::default()
                })
            })
        })
        .inner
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
            ui.label("Standalone player check passed");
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
