use std::path::{Path, PathBuf};

use eframe::egui;

use super::{Choice, Recovery, timestamp_label};

pub(super) fn usage_label(files: usize, bytes: u64) -> String {
    let unit = if files == 1 { "file" } else { "files" };
    let size = match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
    };
    format!("{files} {unit}, {size} across all projects")
}

impl Recovery {
    pub(super) fn damaged_actions(&self, ui: &mut egui::Ui, is_legacy: bool) -> Option<Choice> {
        let path = self.choice.as_deref();
        let fingerprint = path
            .filter(|_| !is_legacy)
            .and_then(|path| self.fingerprint(path).ok());
        ui.push_id((path, fingerprint), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(fingerprint.is_some(), egui::Button::new("Discard"))
                    .on_disabled_hover_text("This recovery copy could not be verified.")
                    .clicked()
                {
                    return fingerprint.map(Choice::Discard);
                }
                ui.button("Keep for later")
                    .clicked()
                    .then_some(Choice::Keep)
            })
            .inner
        })
        .inner
    }

    pub(super) fn actions(
        &self,
        ui: &mut egui::Ui,
        can_restore: bool,
        is_legacy: bool,
        fingerprint: blake3::Hash,
    ) -> Option<Choice> {
        let changed = self.compared_copy_changed();
        // A queued click must not follow a timed replacement at the same path.
        ui.push_id((self.choice.as_deref(), fingerprint), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(can_restore && !changed, egui::Button::new("Restore"))
                    .on_hover_text(
                        "Load the recovered edits into the open project as unsaved changes.",
                    )
                    .on_disabled_hover_text(
                        "Restore requires a clean session and the same base files.",
                    )
                    .clicked()
                {
                    return Some(Choice::Restore);
                }
                let compare = if self.compare.is_some() {
                    "Close comparison"
                } else {
                    "Compare / Open draft"
                };
                if ui.button(compare).clicked() {
                    return Some(Choice::Compare);
                }
                if ui
                    .add_enabled(!is_legacy && !changed, egui::Button::new("Discard"))
                    .on_disabled_hover_text(if changed {
                        "Close the comparison to review the available copy."
                    } else {
                        "Legacy recovery drafts are preserved in the project folder."
                    })
                    .clicked()
                {
                    return Some(Choice::Discard(fingerprint));
                }
                ui.button("Keep for later")
                    .clicked()
                    .then_some(Choice::Keep)
            })
            .inner
        })
        .inner
    }

    pub(super) fn select_copy(&self, ui: &mut egui::Ui, legacy_path: &Path) -> Option<PathBuf> {
        if self.available.len() + usize::from(self.current_copy().is_some()) < 2 {
            return None;
        }
        ui.label("Recovery copies");
        let choices = self
            .current_copy()
            .into_iter()
            .map(|copy| (copy.path(), "Current session".into()))
            .chain(self.available.iter().enumerate().map(|(index, entry)| {
                if entry.path == legacy_path {
                    return (entry.path.as_path(), "Legacy draft".into());
                }
                let age = timestamp_label(Some(entry.modified));
                let kind = if entry.manual { "Manual draft" } else { "Copy" };
                let number = index + 1;
                let caption = match entry.title.as_deref() {
                    Some(title) => format!("{kind} {number} ({title}, {age})"),
                    None => format!("{kind} {number} ({age})"),
                };
                (entry.path.as_path(), caption)
            }));
        let selected = self.choice.as_deref();
        egui::ScrollArea::vertical()
            .id_salt("recovery-copies")
            .max_height(4.0 * ui.spacing().interact_size.y)
            .show(ui, |ui| {
                let mut changed = None;
                for (path, caption) in choices {
                    let row = egui::UiBuilder::new().id(ui.make_persistent_id(path));
                    let clicked = ui
                        .scope_builder(row, |ui| {
                            let response = ui.add(
                                egui::Button::selectable(Some(path) == selected, &caption)
                                    .truncate(),
                            );
                            ui.ctx().accesskit_node_builder(response.id, |node| {
                                node.set_label(caption.as_str())
                            });
                            response.on_hover_text(&caption).clicked()
                        })
                        .inner;
                    if clicked {
                        changed = Some(path.to_owned());
                    }
                }
                changed
            })
            .inner
    }
}
