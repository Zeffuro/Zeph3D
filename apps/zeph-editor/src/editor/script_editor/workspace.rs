use std::path::Path;

use eframe::egui;
use zeph_render::editing::EditSession;

use super::{
    AssetBrowser, FileAction, ScriptEditor, files::Kind, language::source_id, reference::Reference,
};

impl ScriptEditor {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        assets: &mut AssetBrowser,
        root: Option<&Path>,
        session: &mut EditSession,
        scene: &str,
    ) {
        let available_width = ui.available_width();
        let width = (available_width * 0.26)
            .clamp(110.0, 210.0)
            .min(available_width * 0.45);
        let height = ui.available_height().max(0.0);
        let find_function = self.active.is_some_and(|index| {
            let open = &self.documents[index];
            let language = match Kind::of(&open.id) {
                Kind::Luau => &mut self.language,
                Kind::Rust => &mut self.rust_language,
                Kind::Wgsl => &mut self.shader_language,
            };
            language.outline_shortcut(ui, open)
        });
        self.show_outline |= find_function;
        self.hide_sidebar &= !find_function;
        ui.horizontal_top(|ui| {
            if !self.hide_sidebar {
                ui.allocate_ui_with_layout(
                    egui::vec2(width, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width);
                        let select_outline = ui
                            .horizontal(|ui| {
                                if ui.selectable_label(!self.show_outline, "Files").clicked() {
                                    self.show_outline = false;
                                }
                                ui.selectable_label(self.show_outline, "Outline")
                                    .on_hover_text("Find a function (Ctrl+Alt+F)")
                                    .clicked()
                            })
                            .inner;
                        self.show_outline |= select_outline;
                        if self.show_outline {
                            if let Some(index) = self.active {
                                let open = &self.documents[index];
                                let language = match Kind::of(&open.id) {
                                    Kind::Luau => &mut self.language,
                                    Kind::Rust => &mut self.rust_language,
                                    Kind::Wgsl => &mut self.shader_language,
                                };
                                language.show_outline(ui, open, find_function || select_outline);
                            } else {
                                ui.weak("Open a script to see its functions.");
                            }
                        } else {
                            self.show_files(ui, assets, root, session);
                        }
                    },
                );
                ui.separator();
            }
            ui.vertical(|ui| self.show_source(ui, assets, session, root, scene));
        });
        self.show_confirmation(ui.ctx(), assets, session);
        self.show_rename(ui.ctx(), assets, root);
        #[cfg(any(feature = "luau", feature = "wasm"))]
        self.show_insert_dialog(ui.ctx());
        self.show_personal_snippets(ui.ctx());
        if let Some(reference) = &mut self.reference
            && reference.show(ui.ctx())
        {
            self.reference = None;
            self.focus_source = self.active.is_some();
        }
    }

    fn source_tabs(&mut self, ui: &mut egui::Ui) {
        if self.documents.is_empty() {
            return;
        }
        let mut activate = None;
        egui::ScrollArea::horizontal()
            .id_salt("open-source-tabs")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (index, document) in self.documents.iter().enumerate() {
                        let name = document
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        let title = if document.is_dirty() {
                            format!("{name} *")
                        } else {
                            name.into_owned()
                        };
                        if ui
                            .selectable_label(self.active == Some(index), title)
                            .on_hover_text(document.path.display().to_string())
                            .clicked()
                        {
                            activate = Some(index);
                        }
                    }
                });
            });
        if let Some(index) = activate {
            self.activate(Some(index));
        }
    }

    fn show_source(
        &mut self,
        ui: &mut egui::Ui,
        assets: &mut AssetBrowser,
        session: &mut EditSession,
        root: Option<&Path>,
        scene: &str,
    ) {
        self.source_tabs(ui);
        let Some(index) = self.active else {
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.weak("Choose a file or use New Script to create a script or surface shader.");
            return;
        };
        self.rename_history_shortcut(ui, assets);
        let kind = Kind::of(&self.documents[index].id);
        self.sync_source_overlays(index, kind);
        let can_rename = self.can_start_rename();
        let undo_rename = self.rename_history_available(false);
        let redo_rename = self.rename_history_available(true);
        let open = &mut self.documents[index];
        let language = match Kind::of(&open.id) {
            Kind::Luau => &mut self.language,
            Kind::Rust => &mut self.rust_language,
            Kind::Wgsl => &mut self.shader_language,
        };
        if kind != Kind::Wgsl {
            language.set_animation_scope(session, scene, &open.id);
        }
        let source = source_id(open, open.revision);
        let mut rename = kind != Kind::Wgsl
            && ui.memory(|memory| memory.has_focus(source))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F2));
        let mut rename_history = None;
        let mut lookup = ui.memory(|memory| memory.has_focus(source))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::F1));
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if open.can_insert() && language.insert_shortcut(ui, open) {
            self.insertion = Some(super::insertion::Dialog::new(
                open.revision,
                !open.is_luau(),
            ));
            ui.ctx().request_repaint();
        }
        language.go_to_line(ui, open, open.revision);
        let edit = language.edit_docked(ui, open, self.error.as_deref());
        edit.context_menu(|ui| {
            if ui
                .add_enabled(
                    kind != Kind::Wgsl && language.can_define(&open.text),
                    egui::Button::new("Go to Definition"),
                )
                .on_hover_text("Ctrl+click a symbol or press F12")
                .on_disabled_hover_text("Enable language tools to look up definitions")
                .clicked()
            {
                language.define_at_caret(ui.ctx(), open);
                edit.request_focus();
                ui.close();
            }
            if ui.button("Look up API").on_hover_text("Ctrl+F1").clicked() {
                lookup = true;
                ui.close();
            }
            if kind != Kind::Wgsl
                && ui
                    .add_enabled(can_rename, egui::Button::new("Rename Symbol…"))
                    .on_hover_text("F2")
                    .on_disabled_hover_text("Start language tools to rename a symbol")
                    .clicked()
            {
                rename = true;
                ui.close();
            }
            for (enabled, forward, title) in [
                (undo_rename, false, "Undo Rename"),
                (redo_rename, true, "Redo Rename"),
            ] {
                if enabled && ui.button(title).clicked() {
                    rename_history = Some(forward);
                    ui.close();
                }
            }
        });
        if lookup {
            let caret = egui::TextEdit::load_state(ui.ctx(), source)
                .and_then(|state| state.cursor.char_range())
                .map(|range| usize::from(range.primary.index));
            self.reference = Some(Reference::new(
                kind,
                caret.map(|caret| (open.text.as_str(), caret)),
            ));
        }
        if !self.hide_sidebar && self.show_outline && edit.changed() {
            ui.ctx().request_repaint();
        }
        if std::mem::take(&mut self.focus_source) {
            edit.request_focus();
            ui.ctx().request_repaint();
        }
        if edit.has_focus()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S))
        {
            self.save_current(assets, session, index);
        }
        if rename {
            self.begin_rename(ui.ctx());
        }
        if let Some(forward) = rename_history {
            self.rename_history_step(assets, forward);
        }
        if kind != Kind::Wgsl && self.pending.is_none() && self.reference.is_none() {
            self.follow_definition(ui.ctx(), assets, root);
        }
    }

    fn sync_source_overlays(&mut self, index: usize, kind: Kind) {
        let peers = self
            .documents
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index);
        match kind {
            Kind::Luau if std::mem::take(&mut self.luau_overlays_changed) => {
                self.language.set_overlays(peers.filter_map(|(_, doc)| {
                    doc.is_luau()
                        .then_some((doc.path.as_path(), doc.text.as_str()))
                }));
            }
            Kind::Rust if std::mem::take(&mut self.rust_overlays_changed) => {
                let id = &self.documents[index].id;
                self.rust_language
                    .set_overlays(peers.filter_map(|(_, doc)| {
                        (doc.id == *id && doc.is_dirty())
                            .then_some((doc.path.as_path(), doc.text.as_str()))
                    }));
            }
            Kind::Luau | Kind::Rust | Kind::Wgsl => {}
        }
    }

    fn show_confirmation(
        &mut self,
        ctx: &egui::Context,
        assets: &mut AssetBrowser,
        session: &mut EditSession,
    ) {
        let Some((index, action)) = self.pending else {
            return;
        };
        let document = &self.documents[index];
        let heading = match action {
            FileAction::Close => "Close script with unsaved edits?",
            FileAction::Reload => "Reload script from disk and discard edits?",
        };
        let mut choice = None;
        let response =
            egui::Modal::new(egui::Id::new("confirm-script-file-action")).show(ctx, |ui| {
                ui.heading(heading);
                ui.label(document.title());
                ui.horizontal(|ui| {
                    if matches!(action, FileAction::Close) && ui.button("Save and Close").clicked()
                    {
                        choice = Some(true);
                    }
                    if ui.button("Discard Edits").clicked() {
                        choice = Some(false);
                    }
                    if ui.button("Keep Editing").clicked() {
                        ui.close();
                    }
                });
            });
        if let Some(save) = choice {
            self.pending = None;
            let result = if save {
                self.save(assets, session, index).map(drop)
            } else {
                Ok(())
            };
            if let Err(error) =
                result.and_then(|_| self.apply_file_action(assets, session, index, action))
            {
                self.error = Some(format!("Script file: {error:#}"));
            }
        } else if response.should_close() {
            self.pending = None;
        }
    }
}
