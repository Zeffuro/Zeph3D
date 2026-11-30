use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use eframe::egui;
use zeph_pack::{Phase, Receipt};
use zeph_streamline::ExportPolicy;

use crate::editor::workbench_inspector::property_row;

use super::{
    Action, Exporter, LaunchRequest, Mode, Preset, PresetEdit, Profile, Request, Status, Target,
    job, player,
    readiness::{Check, Report},
    validate_preset_name,
};

#[derive(Default)]
pub(super) struct Form {
    root: Option<PathBuf>,
    preset: Preset,
    preset_name: String,
    readiness: Option<Readiness>,
    replace: bool,
    scene: String,
    mute: bool,
}

struct Readiness {
    preset: Preset,
    replace: bool,
    nvidia_enabled: bool,
    report: Report,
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
        self.readiness = None;
    }

    fn readiness(&self, nvidia_enabled: bool) -> Option<&Report> {
        self.readiness
            .as_ref()
            .filter(|value| {
                value.preset == self.preset
                    && value.replace == self.replace
                    && value.nvidia_enabled == nvidia_enabled
            })
            .map(|value| &value.report)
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
                    if let Some(run_action) = self.show_player(ui) {
                        action = Some(run_action);
                    }
                }
                action
            })
            .inner
    }

    fn show_form(
        &mut self,
        ui: &mut egui::Ui,
        enabled: bool,
        presets: &BTreeMap<String, Preset>,
        nvidia_enabled: bool,
    ) -> Option<Action> {
        let form = &mut self.form;
        ui.add_enabled_ui(enabled, |ui| {
            ui.heading("Package settings");
            if let Some(edit) = show_presets(ui, form, presets) {
                return Some(Action::EditPreset(edit));
            }
            property_row(ui, "Target", |ui, row| {
                egui::ComboBox::from_id_salt("export-target")
                    .selected_text(form.preset.target.label())
                    .show_ui(ui, |ui| {
                        for target in Target::ALL {
                            ui.selectable_value(&mut form.preset.target, target, target.label());
                        }
                    })
                    .response
                    .labelled_by(row);
            });
            let platform = form.preset.target.validate();
            if let Err(error) = &platform {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            if ui.button("Game icon and title…").clicked() {
                return Some(Action::OpenBranding);
            }
            property_row(ui, "Output folder", |ui, row| {
                ui.add(
                    egui::TextEdit::singleline(&mut form.preset.output)
                        .hint_text("Package folder path")
                        .desired_width(ui.available_width()),
                )
                .labelled_by(row)
                .on_hover_text(
                    "Use an absolute or project-relative path with an existing parent folder.",
                );
            });
            #[cfg(windows)]
            let browse = ui.button("Choose parent folder…").on_hover_text(
                "Pick where to create the package. The folder name is kept, or defaults to export.",
            ).clicked();
            property_row(ui, "Build profile", |ui, row| {
                egui::ComboBox::from_id_salt("export-profile")
                    .selected_text(profile_label(&form.preset.profile))
                    .show_ui(ui, |ui| {
                        for profile in [Profile::Standalone, Profile::Checked] {
                            let label = profile_label(&profile);
                            ui.selectable_value(&mut form.preset.profile, profile, label);
                        }
                    })
                    .response
                    .labelled_by(row);
            });
            ui.weak(match form.preset.profile {
                Profile::Checked => "Run the packaged player's project check before installation.",
                Profile::Standalone => "Validate and package the project dependencies.",
            });
            ui.collapsing("Player and runtime options", |ui| {
                property_row(ui, "Player executable", |ui, row| {
                    ui.add(
                        egui::TextEdit::singleline(&mut form.preset.player)
                            .hint_text("Player beside the editor")
                            .desired_width(ui.available_width()),
                    )
                    .labelled_by(row)
                    .on_hover_text("Use an absolute path or a path relative to the project.");
                });
                property_row(ui, "NVIDIA runtime", |ui, row| {
                    egui::ComboBox::from_id_salt("export-nvidia")
                        .selected_text(nvidia_label(form.preset.nvidia))
                        .show_ui(ui, |ui| {
                            for policy in [
                                ExportPolicy::Omit,
                                ExportPolicy::IfAvailable,
                                ExportPolicy::Require,
                            ] {
                                ui.selectable_value(
                                    &mut form.preset.nvidia,
                                    policy,
                                    nvidia_label(policy),
                                );
                            }
                        })
                        .response
                        .labelled_by(row);
                });
                if form.preset.nvidia != ExportPolicy::Omit {
                    ui.weak(
                        "Include only for a title authorized to distribute these NVIDIA files.",
                    );
                }
            });
            ui.checkbox(&mut form.replace, "Replace existing package")
                .on_hover_text("Keep the previous package in a sibling backup folder.");
            if ui
                .add_enabled(platform.is_ok(), egui::Button::new("Check readiness"))
                .clicked()
                && let Some(root) = form.root.as_deref()
            {
                form.readiness = Some(Readiness {
                    report: Report::inspect(root, &form.preset, form.replace, nvidia_enabled),
                    preset: form.preset.clone(),
                    replace: form.replace,
                    nvidia_enabled,
                });
            }
            let mut can_validate = platform.is_ok();
            let mut can_export = !form.preset.output.trim().is_empty();
            if let Some(report) = form.readiness(nvidia_enabled) {
                show_check(ui, "Player", &report.player);
                show_check(ui, "Destination", &report.destination);
                show_check(ui, "NVIDIA runtime", &report.nvidia);
                can_validate &= !report.player.blocked() && !report.nvidia.blocked();
                can_export &= !report.destination.blocked();
            }
            ui.horizontal_wrapped(|ui| {
                #[cfg(windows)]
                if browse {
                    return Some(Action::BrowseOutput);
                }
                let mode = if ui
                    .add_enabled(can_validate, egui::Button::new("Validate dependencies"))
                    .clicked()
                {
                    Mode::Preflight
                } else if ui
                    .add_enabled(
                        can_validate && can_export,
                        egui::Button::new(if form.replace {
                            "Replace package"
                        } else {
                            "Export"
                        }),
                    )
                    .clicked()
                {
                    Mode::Export {
                        output: form.preset.output.trim().into(),
                        profile: form.preset.profile.clone(),
                        replace: std::mem::take(&mut form.replace),
                    }
                } else {
                    return None;
                };
                Some(Action::Start(Request {
                    player: form.preset.player.trim().into(),
                    mode,
                    nvidia: form.preset.nvidia,
                    target: form.preset.target,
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

fn show_presets(
    ui: &mut egui::Ui,
    form: &mut Form,
    presets: &BTreeMap<String, Preset>,
) -> Option<PresetEdit> {
    property_row(ui, "Export preset", |ui, row| {
        let selected = presets
            .get(&form.preset_name)
            .is_some_and(|saved| *saved == form.preset);
        egui::ComboBox::from_id_salt("export-preset")
            .selected_text(if selected {
                form.preset_name.as_str()
            } else {
                "Custom"
            })
            .show_ui(ui, |ui| {
                if presets.is_empty() {
                    ui.weak("No saved presets");
                }
                for (name, preset) in presets {
                    if ui
                        .selectable_label(selected && *name == form.preset_name, name)
                        .clicked()
                    {
                        form.apply_preset(name, preset);
                    }
                }
            })
            .response
            .labelled_by(row);
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut form.preset_name)
                .hint_text("Preset name")
                .desired_width(130.0),
        )
        .on_hover_text("Name the current target and package settings.");
        let name = form.preset_name.trim();
        let saved = presets.contains_key(name);
        if ui
            .add_enabled(
                validate_preset_name(name).is_ok(),
                egui::Button::new(if saved {
                    "Update preset"
                } else {
                    "Save preset"
                }),
            )
            .clicked()
        {
            form.preset_name = name.to_owned();
            form.preset.player = form.preset.player.trim().to_owned();
            form.preset.output = form.preset.output.trim().to_owned();
            return Some(PresetEdit::Save {
                name: form.preset_name.clone(),
                preset: form.preset.clone(),
            });
        }
        ui.add_enabled(saved, egui::Button::new("Remove preset"))
            .clicked()
            .then(|| PresetEdit::Remove(name.to_owned()))
    })
    .inner
}

fn show_check(ui: &mut egui::Ui, label: &str, check: &Check) {
    let (color, message) = match check {
        Check::Ready(message) => (ui.visuals().weak_text_color(), message),
        Check::Warning(message) => (ui.visuals().warn_fg_color, message),
        Check::Blocked(message) => (ui.visuals().error_fg_color, message),
    };
    ui.colored_label(color, format!("{label} · {message}"));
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
