use std::collections::BTreeMap;

use eframe::egui;
use zeph_streamline::ExportPolicy;

use super::super::{
    Action, BatchRequest, Exporter, Mode, Preset, PresetEdit, Profile, Request, Target,
    batch::{TargetArtifact, validate_unique_targets},
    readiness::{Check, Report, Verification},
    validate_preset_name,
};
use super::{Form, Readiness, profile_label};
use crate::editor::theme::accessible_text_edit;
use crate::editor::workbench_inspector::property_row;

impl Exporter {
    pub(super) fn show_form(
        &mut self,
        ui: &mut egui::Ui,
        enabled: bool,
        presets: &BTreeMap<String, Preset>,
        nvidia_enabled: bool,
    ) -> Option<Action> {
        let form = &mut self.form;
        ui.add_enabled_ui(enabled, |ui| {
            ui.heading("Profile");
            if let Some(edit) = show_presets(ui, form, presets) {
                return Some(Action::EditPreset(edit));
            }
            property_row(ui, "Validation", |ui, row| {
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
            ui.heading("Targets");
            property_row(ui, "Target", |ui, row| {
                egui::ComboBox::from_id_salt("export-target")
                    .selected_text(form.preset.target.label())
                    .show_ui(ui, |ui| {
                        for target in Target::ALL {
                            let selected_elsewhere =
                                form.preset.additional_targets.iter().any(|entry| {
                                    entry.target.package_target().resolved()
                                        == target.package_target().resolved()
                                });
                            ui.add_enabled_ui(!selected_elsewhere, |ui| {
                                ui.selectable_value(
                                    &mut form.preset.target,
                                    target,
                                    target.label(),
                                );
                            });
                        }
                    })
                    .response
                    .labelled_by(row);
            });
            let local = form.preset.target.package_target().local();
            ui.collapsing(format!("{} options", form.preset.target.label()), |ui| {
                let show_hash = !local || form.preset.player_blake3.is_some();
                player_artifact_fields(
                    ui,
                    form.preset.target,
                    &mut form.preset.player,
                    &mut form.preset.player_blake3,
                    show_hash,
                );
                ui.add_enabled_ui(local, |ui| {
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
                    })
                });
                if local && form.preset.nvidia != ExportPolicy::Omit {
                    ui.weak(
                        "Include only for a title authorized to distribute these NVIDIA files.",
                    );
                }
            });
            additional_targets(ui, &mut form.preset);
            ui.heading("Output");
            const OUTPUT: &str = "Output folder";
            property_row(ui, OUTPUT, |ui, _| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut form.preset.output)
                        .hint_text("Package folder path")
                        .desired_width(ui.available_width()),
                );
                accessible_text_edit(field, OUTPUT, &mut form.preset.output, usize::MAX)
                    .on_hover_text(
                        "Use an absolute or project-relative path with an existing parent folder.",
                    );
            });
            #[cfg(windows)]
            let browse = ui.button("Choose parent folder…").on_hover_text(
                "Pick where to create the package. The folder name is kept, or defaults to export.",
            ).clicked();
            ui.checkbox(&mut form.replace, "Replace existing package")
                .on_hover_text("Keep the previous package in a sibling backup folder.");
            ui.add_enabled(
                !form.replace,
                egui::Checkbox::new(&mut form.resume, "Reuse an identical package"),
            );
            ui.heading("Readiness");
            let batch = !form.preset.additional_targets.is_empty();
            let target_selection = validate_unique_targets(
                std::iter::once(form.preset.target).chain(
                    form.preset
                        .additional_targets
                        .iter()
                        .map(|plan| plan.target),
                ),
            );
            if let Err(error) = &target_selection {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            if ui.button("Check readiness").clicked() {
                form.check_readiness(nvidia_enabled, Verification::ArtifactHash);
            } else if form.readiness(nvidia_enabled).is_none() {
                form.check_readiness(nvidia_enabled, Verification::Header);
            }
            let reports = form.readiness(nvidia_enabled);
            let can_validate = reports.is_some_and(|reports| {
                reports
                    .first()
                    .is_some_and(|(_, report)| report.can_validate())
            });
            let can_export = target_selection.is_ok()
                && reports.is_some_and(|reports| {
                    !reports.is_empty() && reports.iter().all(|(_, report)| report.can_export())
                });
            ui.strong(if can_export {
                "Next export"
            } else {
                "Next export blocked"
            });
            if let Some(reports) = reports {
                for (target, report) in reports {
                    if batch {
                        ui.strong(target.label());
                    }
                    show_check(ui, "Player", &report.player);
                    show_check(ui, "Destination", &report.destination);
                    show_check(ui, "NVIDIA runtime", &report.nvidia);
                }
            }
            ui.horizontal_wrapped(|ui| {
                #[cfg(windows)]
                if browse {
                    return Some(Action::BrowseOutput);
                }
                let mode = if ui
                    .add_enabled(
                        can_export,
                        egui::Button::new(if form.replace {
                            if batch {
                                "Replace packages"
                            } else {
                                "Replace package"
                            }
                        } else if batch {
                            "Export packages"
                        } else {
                            "Export package"
                        }),
                    )
                    .clicked()
                {
                    Mode::Export {
                        output: form.preset.output.trim().into(),
                        profile: form.preset.profile.clone(),
                        replace: std::mem::take(&mut form.replace),
                    }
                } else if ui
                    .collapsing("Tools", |ui| {
                        let label = if batch {
                            format!("Validate dependencies for {}", form.preset.target.label())
                        } else {
                            "Validate dependencies".to_owned()
                        };
                        if ui
                            .add_enabled(can_validate, egui::Button::new(label))
                            .clicked()
                        {
                            return Some(Mode::Preflight);
                        }
                        None
                    })
                    .body_returned
                    .flatten()
                    .is_some()
                {
                    Mode::Preflight
                } else if ui.small_button("Game icon and title…").clicked() {
                    return Some(Action::OpenBranding);
                } else {
                    return None;
                };
                if batch
                    && let Mode::Export {
                        output,
                        profile,
                        replace,
                    } = mode
                {
                    let mut targets = vec![TargetArtifact {
                        target: form.preset.target,
                        player: form.preset.player.clone(),
                        player_blake3: form.preset.player_blake3.clone(),
                        nvidia: form.preset.nvidia,
                    }];
                    targets.extend(form.preset.additional_targets.clone());
                    return Some(Action::StartBatch(BatchRequest {
                        output,
                        profile,
                        replace,
                        resume: form.resume,
                        targets,
                    }));
                }
                Some(Action::Start(Request {
                    player: form.preset.player.trim().into(),
                    mode,
                    nvidia: if local {
                        form.preset.nvidia
                    } else {
                        ExportPolicy::Omit
                    },
                    target: form.preset.target,
                    player_blake3: form.preset.player_blake3.clone(),
                    resume: form.resume,
                }))
            })
            .inner
        })
        .inner
    }
}

impl Form {
    fn check_readiness(&mut self, nvidia_enabled: bool, verification: Verification) {
        let Some(root) = self.root.as_deref() else {
            return;
        };
        let batch = !self.preset.additional_targets.is_empty();
        let inspect = |preset: &Preset| {
            let report = Report::inspect(
                root,
                preset,
                self.replace,
                self.resume,
                nvidia_enabled,
                batch,
                verification,
            );
            (preset.target, report)
        };
        let reports = std::iter::once(inspect(&self.preset))
            .chain(self.preset.additional_targets.iter().map(|plan| {
                inspect(&Preset {
                    target: plan.target,
                    player: plan.player.clone(),
                    player_blake3: plan.player_blake3.clone(),
                    nvidia: plan.nvidia,
                    output: self.preset.output.clone(),
                    profile: self.preset.profile.clone(),
                    additional_targets: Vec::new(),
                })
            }))
            .collect();
        self.readiness = Some(Readiness {
            preset: self.preset.clone(),
            replace: self.replace,
            resume: self.resume,
            nvidia_enabled,
            reports,
        });
    }
}

fn additional_targets(ui: &mut egui::Ui, preset: &mut Preset) {
    let primary = preset.target.package_target().resolved();
    ui.horizontal_wrapped(|ui| {
        for target in Target::ALL {
            let existing = preset
                .additional_targets
                .iter()
                .position(|plan| plan.target == target);
            let resolved = target.package_target().resolved();
            if existing.is_none()
                && (target.is_current()
                    || resolved == primary
                    || preset
                        .additional_targets
                        .iter()
                        .any(|plan| plan.target.package_target().resolved() == resolved))
            {
                continue;
            }
            let mut selected = existing.is_some();
            if ui.checkbox(&mut selected, target.label()).changed() {
                if let Some(index) = existing {
                    preset.additional_targets.remove(index);
                } else {
                    preset.additional_targets.push(TargetArtifact {
                        target,
                        player: String::new(),
                        player_blake3: None,
                        nvidia: ExportPolicy::Omit,
                    });
                }
            }
        }
    });
    for plan in &mut preset.additional_targets {
        ui.collapsing(format!("{} options", plan.target.label()), |ui| {
            player_artifact_fields(
                ui,
                plan.target,
                &mut plan.player,
                &mut plan.player_blake3,
                true,
            );
        });
    }
}

fn player_artifact_fields(
    ui: &mut egui::Ui,
    target: Target,
    player: &mut String,
    player_blake3: &mut Option<String>,
    show_hash: bool,
) {
    let target_name = target.label();
    property_row(ui, "Player executable", |ui, row| {
        let mut field = egui::TextEdit::singleline(player).desired_width(ui.available_width());
        if target.package_target().local() {
            field = field.hint_text("Player beside the editor");
        }
        let response = ui.add(field).labelled_by(row);
        accessible_text_edit(
            response,
            &format!("{target_name} player executable"),
            player,
            usize::MAX,
        )
        .on_hover_text("Use an absolute path or a path relative to the project.");
    });
    if show_hash {
        let mut hash = player_blake3.clone().unwrap_or_default();
        property_row(ui, "Player BLAKE3", |ui, row| {
            let response = ui
                .add(egui::TextEdit::singleline(&mut hash).desired_width(ui.available_width()))
                .labelled_by(row);
            accessible_text_edit(
                response,
                &format!("{target_name} player BLAKE3"),
                &mut hash,
                usize::MAX,
            )
            .on_hover_text("Expected hash from the player build or artifact receipt.");
        });
        *player_blake3 = (!hash.trim().is_empty()).then(|| hash.trim().to_owned());
    }
}

fn show_presets(
    ui: &mut egui::Ui,
    form: &mut Form,
    presets: &BTreeMap<String, Preset>,
) -> Option<PresetEdit> {
    property_row(ui, "Saved profile", |ui, row| {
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
                    ui.weak("No saved profiles");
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
        const PROFILE_NAME: &str = "Profile name";
        let field = ui.add(
            egui::TextEdit::singleline(&mut form.preset_name)
                .hint_text(PROFILE_NAME)
                .desired_width(130.0),
        );
        accessible_text_edit(field, PROFILE_NAME, &mut form.preset_name, usize::MAX)
            .on_hover_text("Name the current target and package settings.");
        let name = form.preset_name.trim();
        let saved = presets.contains_key(name);
        if ui
            .add_enabled(
                validate_preset_name(name).is_ok(),
                egui::Button::new(if saved {
                    "Update profile"
                } else {
                    "Save profile"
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
        ui.add_enabled(saved, egui::Button::new("Remove profile"))
            .clicked()
            .then(|| PresetEdit::Remove(name.to_owned()))
    })
    .inner
}

fn show_check(ui: &mut egui::Ui, label: &str, check: &Check) {
    let (color, message) = match check {
        Check::Ready(message) => (ui.visuals().weak_text_color(), message),
        Check::Warning(message) | Check::Pending(message) => (ui.visuals().warn_fg_color, message),
        Check::Blocked(message) | Check::Unsupported(message) => {
            (ui.visuals().error_fg_color, message)
        }
    };
    ui.colored_label(color, format!("{label}. {message}"));
}

fn nvidia_label(policy: ExportPolicy) -> &'static str {
    match policy {
        ExportPolicy::Omit => "Omit",
        ExportPolicy::IfAvailable => "Include if available",
        ExportPolicy::Require => "Require inclusion",
    }
}

#[cfg(test)]
mod tests {
    use egui::accesskit::{
        Action as AccessAction, ActionData, ActionRequest, Role, Toggled, TreeId,
    };

    use super::*;
    use crate::editor::exporter::readiness::write_player_fixture;

    #[test]
    fn export_profile_accepts_accessible_name_and_output_edits() {
        let context = egui::Context::default();
        context.enable_accesskit();
        let mut exporter = Exporter::default();
        let mut draw = |events| {
            let mut action = None;
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = exporter.show_form(ui, true, &BTreeMap::new(), false);
                },
            );
            (
                action,
                output.platform_output.accesskit_update.unwrap().nodes,
            )
        };
        let (_, initial) = draw(Vec::new());
        let inputs = [
            ("Profile name", "Delivery"),
            ("Output folder", "packages/main"),
        ];
        let replacements = inputs
            .into_iter()
            .map(|(label, value)| {
                let (id, _) = initial
                    .iter()
                    .find(|(_, node)| node.role() == Role::TextInput && node.label() == Some(label))
                    .unwrap_or_else(|| panic!("missing editable {label}"));
                egui::Event::AccessKitActionRequest(ActionRequest {
                    action: AccessAction::SetValue,
                    target_tree: TreeId::ROOT,
                    target_node: *id,
                    data: Some(ActionData::Value(value.into())),
                })
            })
            .collect();
        let (_, edited) = draw(replacements);
        let (save, _) = edited
            .iter()
            .find(|(_, node)| node.label() == Some("Save profile") && !node.is_disabled())
            .expect("enabled Save profile");
        let (action, _) = draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: AccessAction::Click,
            target_tree: TreeId::ROOT,
            target_node: *save,
            data: None,
        })]);
        let Some(Action::EditPreset(PresetEdit::Save { name, preset })) = action else {
            panic!("expected profile save action");
        };
        assert_eq!(name, "Delivery");
        assert_eq!(preset.output, "packages/main");
    }

    #[test]
    fn export_profile_accepts_target_specific_accessible_artifact_edits() {
        let context = egui::Context::default();
        context.enable_accesskit();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut exporter = Exporter::default();
        exporter.form.preset.target = Target::Linux;
        exporter.form.preset.player_blake3 = Some("old".into());
        exporter
            .form
            .preset
            .additional_targets
            .push(TargetArtifact {
                target: Target::Macos,
                player: String::new(),
                player_blake3: None,
                nvidia: ExportPolicy::Omit,
            });
        let mut draw = |events| {
            let mut action = None;
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(720.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = exporter.show_form(ui, true, &BTreeMap::new(), false);
                },
            );
            (
                action,
                output.platform_output.accesskit_update.unwrap().nodes,
            )
        };
        let (_, initial) = draw(Vec::new());
        let request = |target_node, action, data| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data,
            })
        };
        let open = ["Linux options", "macOS options"]
            .into_iter()
            .map(|label| {
                let (id, _) = initial
                    .iter()
                    .find(|(_, node)| node.label() == Some(label))
                    .unwrap_or_else(|| panic!("missing target options {label}"));
                request(*id, AccessAction::Click, None)
            })
            .collect();
        let (_, opened) = draw(open);
        let replace = [
            ("Linux player executable", "players/linux"),
            ("Linux player BLAKE3", "  linux-hash  "),
            ("macOS player executable", "players/macos"),
            ("macOS player BLAKE3", "macos-hash"),
            ("Profile name", "Delivery"),
        ]
        .into_iter()
        .map(|(label, value)| {
            let (id, _) = initial
                .iter()
                .chain(&opened)
                .find(|(_, node)| {
                    node.role() == Role::TextInput
                        && node.label() == Some(label)
                        && node.supports_action(AccessAction::SetValue)
                })
                .unwrap_or_else(|| panic!("missing SetValue input {label}"));
            request(
                *id,
                AccessAction::SetValue,
                Some(ActionData::Value(value.into())),
            )
        })
        .collect();
        let (_, edited) = draw(replace);
        let (save, _) = edited
            .iter()
            .find(|(_, node)| node.label() == Some("Save profile") && !node.is_disabled())
            .expect("enabled Save profile");
        let (action, _) = draw(vec![request(*save, AccessAction::Click, None)]);
        let Some(Action::EditPreset(PresetEdit::Save { name, preset })) = action else {
            panic!("expected profile save action");
        };
        assert_eq!(name, "Delivery");
        assert_eq!(preset.player, "players/linux");
        assert_eq!(preset.player_blake3.as_deref(), Some("linux-hash"));
        assert_eq!(preset.additional_targets[0].player, "players/macos");
        assert_eq!(
            preset.additional_targets[0].player_blake3.as_deref(),
            Some("macos-hash")
        );
    }

    #[test]
    fn saved_batch_with_duplicate_resolved_target_can_be_repaired() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let host = Target::ALL
            .into_iter()
            .find(|target| !target.is_current() && target.package_target().local())
            .expect("an explicit target for the host platform");
        write_player_fixture(
            &project.path().join("player"),
            host,
            cfg!(target_arch = "aarch64"),
        )?;
        let preset = Preset {
            player: "player".into(),
            output: "builds".into(),
            additional_targets: vec![TargetArtifact {
                target: host,
                player: "player".into(),
                player_blake3: None,
                nvidia: ExportPolicy::Omit,
            }],
            ..Preset::default()
        };
        let presets = BTreeMap::from([("Delivery".into(), preset.clone())]);
        let mut exporter = Exporter::default();
        exporter.form.root = Some(project.path().to_path_buf());
        exporter.form.apply_preset("Delivery", &preset);

        let context = egui::Context::default();
        context.enable_accesskit();
        let mut draw = |events| {
            context
                .run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(640.0, 1000.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        assert!(exporter.show_form(ui, true, &presets, false).is_none());
                    },
                )
                .platform_output
                .accesskit_update
                .expect("Export accessibility tree")
                .nodes
        };
        let initial = draw(Vec::new());
        assert!(
            initial
                .iter()
                .any(|(_, node)| { node.label() == Some("Export packages") && node.is_disabled() })
        );
        let diagnostic = format!(
            "More than one target exports to {}.",
            host.package_target().directory()
        );
        assert!(initial.iter().any(|(_, node)| {
            node.role() == Role::Label
                && node
                    .value()
                    .is_some_and(|value| value.starts_with(&diagnostic))
        }));
        let (checkbox, _) = initial
            .iter()
            .find(|(_, node)| {
                node.role() == Role::CheckBox
                    && node.label() == Some(host.label())
                    && node.toggled() == Some(Toggled::True)
                    && !node.is_disabled()
            })
            .expect("enabled checkbox for the conflicting target");
        let repaired = draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: AccessAction::Click,
            target_tree: TreeId::ROOT,
            target_node: *checkbox,
            data: None,
        })]);
        assert!(exporter.form.preset.additional_targets.is_empty());
        assert!(
            repaired
                .iter()
                .any(|(_, node)| { node.label() == Some("Export package") && !node.is_disabled() })
        );
        Ok(())
    }
}
