use anyhow::{Result, ensure};
use eframe::egui;

use super::Editor;
use crate::editor::assets::{file_drop_target, source_import::is_source};

#[cfg(all(test, feature = "wasm"))]
mod tests;

impl Editor {
    pub(super) fn script_file_drop(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect().intersect(ui.clip_rect());
        let Some(target) = file_drop_target(ui, rect) else {
            return;
        };
        if target.released {
            let paths = target.take_paths(ui.ctx());
            let result: Result<()> = (|| {
                self.ensure_editing()?;
                ensure!(self.document.is_some(), "Open a project first");
                ensure!(
                    !paths.is_empty() && paths.iter().all(|path| is_source(path)),
                    "Drop Luau, Lua, Rust or WGSL source files"
                );
                self.assets
                    .submit_intake_file_drop(paths, None, target.wayland_generation)
            })();
            match result {
                Ok(()) => self.status = "Importing source files".into(),
                Err(error) => self.script_editor.error = Some(format!("Import source: {error:#}")),
            }
            ui.ctx().request_repaint();
        } else {
            let color = ui.visuals().selection.stroke.color;
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                3.0,
                egui::Stroke::new(2.0, color),
                egui::StrokeKind::Inside,
            );
            ui.colored_label(color, "Drop Luau, Lua, Rust or WGSL source files");
        }
    }

    pub(in crate::editor) fn finish_script_file_drop(&mut self) {
        let result = self.assets.take_finished_source_intake();
        if let Some(message) = result.errors.first() {
            self.script_editor.error = Some(message.clone());
            self.error = Some(message.clone());
        }
        let mut opened = 0;
        for file in result.files {
            match self.script_editor.open_search_hit(&self.assets, file, None) {
                Ok(()) => opened += 1,
                Err(error) => {
                    self.script_editor.error = Some(format!("Open imported source: {error:#}"))
                }
            }
        }
        if opened > 0 {
            self.status = format!("Opened {opened} source file(s) in Scripts");
        }
        #[cfg(feature = "wasm")]
        self.queue_rust_file_imports(result.rust);
    }
}

#[cfg(feature = "wasm")]
use zeph_asset::AssetId;

#[cfg(feature = "wasm")]
use crate::editor::{
    assets::source_import::RustImport,
    project_rust::{source_path, sources},
};

#[cfg(feature = "wasm")]
pub(super) struct Dialog {
    file: RustImport,
    crates: Option<Vec<AssetId>>,
    crate_id: Option<AssetId>,
    error: Option<String>,
}

#[cfg(feature = "wasm")]
impl Editor {
    fn queue_rust_file_imports(&mut self, files: Vec<RustImport>) {
        if files.is_empty() {
            return;
        }
        for file in files {
            if self.script_editor.rust_imports.len() == 64 {
                self.script_editor.error = Some("The Rust import queue is full".into());
                break;
            }
            if self
                .script_editor
                .rust_imports
                .iter()
                .all(|pending| pending.file.input != file.input)
            {
                self.script_editor.rust_imports.push_back(Dialog {
                    file,
                    crates: None,
                    crate_id: None,
                    error: None,
                });
            }
        }
        self.script_editor.request_focus = true;
    }

    pub(super) fn show_rust_file_import(&mut self, ctx: &egui::Context) {
        let Some(mut pending) = self.script_editor.rust_imports.pop_front() else {
            return;
        };
        let Some(doc) = &self.document else { return };
        if pending.crates.is_none() {
            let root = doc.project_root_identity();
            let mut crates: Vec<_> = sources::crate_candidates(root)
                .take(1024)
                .flatten()
                .filter(|id| source_path(root, id).is_ok())
                .collect();
            crates.sort();
            pending.crate_id = self
                .script_editor
                .active
                .map(|index| &self.script_editor.documents[index].id)
                .filter(|id| crates.binary_search(id).is_ok())
                .cloned();
            pending.crates = Some(crates);
        }
        let mut import = false;
        let mut dirty = false;
        let modal = egui::Modal::new(egui::Id::new("import-rust-source")).show(ctx, |ui| {
            ui.heading("Import Rust Source");
            if let Some(name) = pending.file.input.file_name() {
                ui.label(name.to_string_lossy());
            }
            egui::ComboBox::from_id_salt("rust-import-destination")
                .selected_text(
                    pending
                        .crate_id
                        .as_ref()
                        .map_or("New gameplay crate", AssetId::as_str),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut pending.crate_id, None, "New gameplay crate");
                    for id in pending.crates.iter().flatten() {
                        ui.selectable_value(&mut pending.crate_id, Some(id.clone()), id.as_str());
                    }
                });
            let module = pending.crate_id.is_some();
            ui.label(if module {
                "Copies into src/ and declares the module in lib.rs."
            } else {
                "Creates a gameplay crate with this file as src/lib.rs."
            });
            let entry = ui.add(
                egui::TextEdit::singleline(&mut pending.file.name)
                    .hint_text(if module { "Module name" } else { "Crate name" })
                    .char_limit(40),
            );
            if entry.changed() {
                pending.error = None;
            }
            let name_valid = sources::module_name(&pending.file.name).is_ok();
            if !name_valid {
                ui.weak("Use lowercase letters, digits or underscores, starting with a letter.");
            }
            dirty = pending
                .crate_id
                .as_ref()
                .and_then(|id| self.script_editor.crate_entry_index(id))
                .is_some_and(|index| self.script_editor.documents[index].is_dirty());
            if dirty {
                ui.label("Importing this module also saves your lib.rs edits.");
            }
            if let Some(error) = &pending.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                let caption = if dirty {
                    "Save lib.rs & Import"
                } else {
                    "Import Source"
                };
                import = ui
                    .add_enabled(
                        name_valid && self.can_create_rust_module(),
                        egui::Button::new(caption),
                    )
                    .clicked();
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
            });
        });
        if import {
            match self.import_rust_file(&pending, dirty) {
                Ok(()) => {
                    ctx.request_repaint();
                    return;
                }
                Err(error) => pending.error = Some(format!("{error:#}")),
            }
        } else if modal.should_close() {
            ctx.request_repaint();
            return;
        }
        self.script_editor.rust_imports.push_front(pending);
    }

    fn import_rust_file(&mut self, pending: &Dialog, dirty: bool) -> Result<()> {
        let source = &pending.file.source;
        let name = &pending.file.name;
        if let Some(id) = &pending.crate_id {
            let relative = sources::module_name(name)?;
            let root = self
                .document
                .as_ref()
                .expect("open project")
                .project_root_identity();
            if sources::path(root, id, &relative)
                .and_then(|path| sources::read_source(&path))
                .is_ok_and(|existing| existing == *source)
            {
                self.script_editor
                    .open_source(&self.assets, id.clone(), Some(relative))?;
            } else {
                self.create_rust_source_module(id, name, dirty, source)?;
            }
        } else {
            self.import_project_rust_entry(name, source)?;
            self.script_editor.files.invalidate();
        }
        self.script_editor.error = None;
        self.status = "Opened imported Rust source".into();
        Ok(())
    }
}
