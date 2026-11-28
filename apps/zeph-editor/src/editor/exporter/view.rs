use std::path::Path;

use eframe::egui;
use zeph_pack::{Phase, Receipt};
use zeph_streamline::ExportPolicy;

use crate::editor::workbench_inspector::property_row;

use super::{Action, Exporter, LaunchRequest, Mode, Profile, Request, Status, job, player};

#[derive(Default)]
pub(super) struct Form {
    player: String,
    output: String,
    profile: Profile,
    replace: bool,
    scene: String,
    mute: bool,
    nvidia: ExportPolicy,
}

impl Exporter {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        available: bool,
        project_root: Option<&Path>,
    ) -> Option<Action> {
        egui::ScrollArea::vertical()
            .id_salt("export-panel")
            .show(ui, |ui| {
                if let Some(root) = project_root {
                    ui.weak(root.display().to_string());
                }
                let mut action = self.show_form(ui, available && !self.is_busy());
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
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if let Some(package) = &self.package {
                    ui.separator();
                    ui.strong("Latest package");
                    if let Some(output) = &package.receipt.output {
                        ui.label(output.display().to_string());
                    }
                    show_source(ui, &package.snapshot.source, package.snapshot.revision);
                    show_receipt(ui, &package.receipt);
                    if let Some(run_action) = self.show_player(ui) {
                        action = Some(run_action);
                    }
                }
                action
            })
            .inner
    }

    fn show_form(&mut self, ui: &mut egui::Ui, enabled: bool) -> Option<Action> {
        let form = &mut self.form;
        ui.add_enabled_ui(enabled, |ui| {
            ui.heading("Package settings");
            property_row(ui, "Player executable", |ui, row| {
                ui.add(
                    egui::TextEdit::singleline(&mut form.player)
                        .hint_text("Player beside the editor")
                        .desired_width(ui.available_width()),
                )
                .labelled_by(row)
                .on_hover_text("Use an absolute path or a path relative to the project.");
            });
            property_row(ui, "Output folder", |ui, row| {
                ui.add(
                    egui::TextEdit::singleline(&mut form.output)
                        .hint_text("Package folder path")
                        .desired_width(ui.available_width()),
                )
                .labelled_by(row)
                .on_hover_text(
                    "Use an absolute or project-relative path with an existing parent folder.",
                );
            });
            ui.checkbox(&mut form.replace, "Replace existing package")
                .on_hover_text("Keep the previous package in a sibling backup folder.");
            property_row(ui, "NVIDIA runtime", |ui, row| {
                egui::ComboBox::from_id_salt("export-nvidia")
                    .selected_text(nvidia_label(form.nvidia))
                    .show_ui(ui, |ui| {
                        for policy in [
                            ExportPolicy::Omit,
                            ExportPolicy::IfAvailable,
                            ExportPolicy::Require,
                        ] {
                            ui.selectable_value(&mut form.nvidia, policy, nvidia_label(policy));
                        }
                    })
                    .response
                    .labelled_by(row);
            });
            if form.nvidia != ExportPolicy::Omit {
                ui.weak("Include only for a title authorized to distribute these NVIDIA files.");
            }
            property_row(ui, "Build profile", |ui, row| {
                egui::ComboBox::from_id_salt("export-profile")
                    .selected_text(profile_label(&form.profile))
                    .show_ui(ui, |ui| {
                        for profile in [Profile::Standalone, Profile::Checked] {
                            let label = profile_label(&profile);
                            ui.selectable_value(&mut form.profile, profile, label);
                        }
                    })
                    .response
                    .labelled_by(row)
                    .on_hover_text(
                        "Checked runs the staged player's project check before installation.",
                    );
            });
            ui.horizontal_wrapped(|ui| {
                let mode = if ui.button("Validate").clicked() {
                    Mode::Preflight
                } else if ui
                    .add_enabled(
                        !form.output.trim().is_empty(),
                        egui::Button::new(if form.replace {
                            "Replace package"
                        } else {
                            "Export"
                        }),
                    )
                    .clicked()
                {
                    Mode::Export {
                        output: form.output.trim().into(),
                        profile: form.profile.clone(),
                        replace: std::mem::take(&mut form.replace),
                    }
                } else {
                    return None;
                };
                Some(Action::Start(Request {
                    player: form.player.trim().into(),
                    mode,
                    nvidia: form.nvidia,
                }))
            })
            .inner
        })
        .inner
    }

    fn show_outcome(&self, ui: &mut egui::Ui) {
        if let Some(result) = &self.result {
            match result.status {
                Status::Succeeded => match result.snapshot.mode {
                    Mode::Preflight => {
                        ui.label("Validation passed");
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
    if receipt.checked_player {
        ui.label("Standalone player check passed");
    }
    if let Some(previous) = &receipt.previous_output {
        ui.label("Previous package");
        ui.label(previous.display().to_string());
    }
    ui.collapsing("Receipt details", |ui| {
        ui.label(format!("Manifest hash {}", receipt.manifest_hash));
        if let Some(player) = &receipt.player {
            ui.label(player.display().to_string());
        }
    });
}

fn nvidia_label(policy: ExportPolicy) -> &'static str {
    match policy {
        ExportPolicy::Omit => "Omit",
        ExportPolicy::IfAvailable => "Include if available",
        ExportPolicy::Require => "Require inclusion",
    }
}

fn counts(files: usize, bytes: u64) -> String {
    format!("{files} files, {bytes} bytes")
}
