use std::sync::atomic::Ordering;

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;

use super::{Editor, NEXT_BUFFER, ScriptEditor};
use crate::editor::project_rust::sources::module_name;

pub(super) struct Dialog {
    crate_id: AssetId,
    name: String,
    focus: bool,
    error: Option<String>,
}

impl Dialog {
    pub(super) fn new(crate_id: AssetId) -> Self {
        Self {
            crate_id,
            name: String::new(),
            focus: true,
            error: None,
        }
    }
}

impl ScriptEditor {
    pub(super) fn crate_entry_index(&self, id: &AssetId) -> Option<usize> {
        self.documents
            .iter()
            .position(|open| open.id == *id && open.module.is_none())
    }
}

impl Editor {
    pub(in crate::editor) fn can_create_rust_module(&self) -> bool {
        self.document.is_some()
            && !self.play.active()
            && !self.session.has_active_transaction()
            && !self.rust_build_running()
    }

    pub(super) fn new_rust_module_button(
        &mut self,
        ui: &mut egui::Ui,
        crate_id: &AssetId,
        enabled: bool,
    ) -> bool {
        let clicked = ui
            .add_enabled(enabled, egui::Button::new("New Module…"))
            .on_hover_text("Create a source file in this Rust crate and declare it in lib.rs.")
            .clicked();
        if clicked {
            self.script_editor.new_module = Some(Dialog::new(crate_id.clone()));
        }
        clicked
    }

    pub(super) fn show_new_rust_module(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.script_editor.new_module.take() else {
            return;
        };
        let dirty = self
            .script_editor
            .crate_entry_index(&dialog.crate_id)
            .is_some_and(|index| self.script_editor.documents[index].is_dirty());
        let mut create = false;
        let modal = egui::Modal::new(egui::Id::new("create-rust-module")).show(ctx, |ui| {
            ui.heading("New Rust Module");
            ui.label(dialog.crate_id.as_str());
            let input = ui.add(
                egui::TextEdit::singleline(&mut dialog.name)
                    .hint_text("Module name")
                    .desired_width(270.0)
                    .char_limit(64),
            );
            if std::mem::take(&mut dialog.focus) {
                input.request_focus();
            }
            if input.changed() {
                dialog.error = None;
            }
            let parsed = (!dialog.name.is_empty()).then(|| module_name(&dialog.name));
            match &parsed {
                Some(Ok(path)) => {
                    ui.monospace(format!("src/{}", path.display()));
                }
                Some(Err(error)) => {
                    ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                }
                None => {
                    ui.weak("Use lowercase letters, digits or underscores.");
                }
            }
            if dirty {
                ui.label("Creating this module will also save your current lib.rs edits.");
            }
            if let Some(error) = &dialog.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                let caption = if dirty {
                    "Save lib.rs & Create"
                } else {
                    "Create Module"
                };
                let enabled = parsed.is_some_and(|result| result.is_ok());
                create = ui
                    .add_enabled(enabled, egui::Button::new(caption))
                    .clicked()
                    || enabled
                        && input.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
            });
        });
        if create {
            match self.create_rust_module(&dialog.crate_id, &dialog.name, dirty) {
                Ok(()) => {
                    ctx.request_repaint();
                    return;
                }
                Err(error) => dialog.error = Some(format!("{error:#}")),
            }
        } else if modal.should_close() {
            return;
        }
        self.script_editor.new_module = Some(dialog);
    }

    fn create_rust_module(&mut self, id: &AssetId, name: &str, save_entry: bool) -> Result<()> {
        self.create_rust_source_module(id, name, save_entry, "")
    }

    pub(super) fn create_rust_source_module(
        &mut self,
        id: &AssetId,
        name: &str,
        save_entry: bool,
        source: &str,
    ) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        ensure!(
            !self.rust_build_running(),
            "Wait for the current Rust build to finish"
        );
        let root = self
            .document
            .as_ref()
            .context("Open a project first")?
            .project_root_identity();
        let entry_path = crate::editor::project_rust::source_path(root, id)?;
        let crate_root = entry_path
            .ancestors()
            .nth(2)
            .context("Missing Rust crate directory")?;
        let index = self.script_editor.crate_entry_index(id);
        let entry = index.map(|index| &self.script_editor.documents[index]);
        ensure!(
            save_entry || entry.is_none_or(|open| !open.is_dirty()),
            "Save lib.rs before creating a module"
        );
        let snapshot =
            entry.map(|open| (open.path.as_path(), open.saved.as_str(), open.text.as_str()));
        let (module, updated) = self.assets.create_rust_module(id, name, snapshot, source)?;
        if let Some(index) = index {
            let entry = &mut self.script_editor.documents[index];
            entry.saved.clone_from(&updated);
            entry.text = updated;
            entry.revision = NEXT_BUFFER.fetch_add(1, Ordering::Relaxed);
        }
        self.script_editor.files.invalidate();
        self.script_editor.rust_overlays_changed = true;
        self.script_editor
            .rust_language
            .discard_rust_overlay(crate_root);
        self.script_editor
            .open_source(&self.assets, id.clone(), Some(module.clone()))
            .with_context(|| {
                format!("Created {}. Open it from the Files list.", module.display())
            })?;
        self.script_editor.show_outline = false;
        self.script_editor.error = None;
        self.status = format!("Created src/{}", module.display());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
