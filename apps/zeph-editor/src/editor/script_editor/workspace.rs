use std::path::Path;

use eframe::egui;

use super::{
    AssetBrowser, FileAction, ScriptEditor, files::Kind, language::source_id, reference::Reference,
};

impl ScriptEditor {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        assets: &mut AssetBrowser,
        root: Option<&Path>,
    ) {
        let available_width = ui.available_width();
        let width = (available_width * 0.26)
            .clamp(110.0, 210.0)
            .min(available_width * 0.45);
        let height = ui.available_height().max(0.0);
        let find_function = self.active.is_some_and(|index| {
            let open = &self.documents[index];
            let language = if open.is_luau() {
                &mut self.language
            } else {
                &mut self.rust_language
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
                                let language = if open.is_luau() {
                                    &mut self.language
                                } else {
                                    &mut self.rust_language
                                };
                                language.show_outline(ui, open, find_function || select_outline);
                            } else {
                                ui.weak("Open a script to see its functions.");
                            }
                        } else {
                            self.show_files(ui, assets, root);
                        }
                    },
                );
                ui.separator();
            }
            ui.vertical(|ui| self.show_source(ui, assets, root));
        });
        self.show_confirmation(ui.ctx(), assets);
        #[cfg(any(feature = "luau", feature = "wasm"))]
        self.show_insert_dialog(ui.ctx());
        if let Some(reference) = &mut self.reference
            && reference.show(ui.ctx())
        {
            self.reference = None;
            self.focus_source = self.active.is_some();
        }
    }

    fn show_source(&mut self, ui: &mut egui::Ui, assets: &mut AssetBrowser, root: Option<&Path>) {
        let Some(index) = self.active else {
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.weak("Open a project script or choose Edit Script in the Inspector.");
            return;
        };
        if !self.documents[index].is_luau() && std::mem::take(&mut self.rust_overlays_changed) {
            self.rust_language
                .set_overlays(
                    self.documents
                        .iter()
                        .enumerate()
                        .filter_map(|(other, document)| {
                            (other != index
                                && document.id == self.documents[index].id
                                && document.is_dirty())
                            .then_some((document.path.as_path(), document.text.as_str()))
                        }),
                );
        }
        let open = &mut self.documents[index];
        let language = if open.is_luau() {
            &mut self.language
        } else {
            &mut self.rust_language
        };
        let kind = Kind::of(&open.id);
        let source = source_id(open, open.revision);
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
                    language.can_define(&open.text),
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
            self.save_current(assets, index);
        }
        if self.pending.is_none() && self.reference.is_none() {
            self.follow_definition(ui.ctx(), assets, root);
        }
    }

    fn show_confirmation(&mut self, ctx: &egui::Context, assets: &mut AssetBrowser) {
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
                self.save(assets, index)
            } else {
                Ok(())
            };
            if let Err(error) = result.and_then(|_| self.apply_file_action(assets, index, action)) {
                self.error = Some(format!("Script file: {error:#}"));
            }
        } else if response.should_close() {
            self.pending = None;
        }
    }
}
