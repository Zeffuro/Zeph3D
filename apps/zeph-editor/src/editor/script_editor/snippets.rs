use std::{ops::Range, path::Path};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::{
    Editor, ScriptDocument, ScriptEditor,
    files::Kind,
    language::{char_to_byte, source_id},
};

mod library;
use library::{MAX_NAME_CHARS, Snippet, Store};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct PersonalSnippets {
    store: Store,
    dialog: Option<Dialog>,
}

impl Editor {
    pub(in crate::editor) fn set_script_snippet_directory(&mut self, directory: Option<&Path>) {
        self.script_editor.snippets.store.directory = directory.map(Path::to_owned);
    }
}

impl ScriptEditor {
    pub(super) fn open_personal_snippets(&mut self, ctx: &egui::Context) {
        let Some(open) = self.active.map(|index| &self.documents[index]) else {
            return;
        };
        let result = Target::capture(ctx, open).and_then(|target| {
            self.snippets
                .store
                .load()
                .map(|entries| Dialog::new(target, entries))
        });
        match result {
            Ok(dialog) => self.snippets.dialog = Some(dialog),
            Err(error) => {
                self.error = Some(format!("Could not open personal snippets. {error:#}"));
                self.focus_source = true;
            }
        }
    }

    pub(super) fn show_personal_snippets(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.snippets.dialog else {
            return;
        };
        let Some(action) = dialog.show(ctx) else {
            return;
        };
        if matches!(action, Action::Close) {
            self.snippets.dialog = None;
            self.focus_source = self.active.is_some();
            return;
        }
        if matches!(action, Action::Back) {
            dialog.mode = Mode::Browse;
            dialog.focus_input = true;
            dialog.error = None;
            return;
        }
        let active = self.active;
        let result = match action {
            Action::Save(name) => dialog
                .target
                .source(active.map(|index| &self.documents[index]))
                .and_then(|open| {
                    self.snippets.store.add(Snippet {
                        name: name.trim().into(),
                        language: dialog.target.kind,
                        source: open.text[dialog.target.range.clone()].to_owned(),
                    })
                }),
            Action::Delete(index) => self.snippets.store.remove(&dialog.entries[index]),
            Action::Insert(index) => {
                let open = active.map(|index| &mut self.documents[index]);
                let result = dialog.target.check(open.as_deref()).and_then(|()| {
                    let open = open.context("The source document closed")?;
                    let code = &dialog.entries[index].source;
                    let range = dialog.target.range.clone();
                    ensure!(
                        open.text.len() - range.len() + code.len()
                            <= zeph_asset::MAX_SCRIPT_SOURCE_BYTES,
                        "The insertion would exceed the 64 KiB source limit"
                    );
                    let language = match dialog.target.kind {
                        Kind::Luau => &mut self.language,
                        Kind::Rust => &mut self.rust_language,
                        Kind::Wgsl => &mut self.shader_language,
                    };
                    language.replace_source(ctx, open, range, code);
                    Ok(())
                });
                if let Err(error) = result {
                    dialog.error = Some(error.to_string());
                } else {
                    self.snippets.dialog = None;
                    self.focus_source = true;
                }
                return;
            }
            Action::Back | Action::Close => unreachable!(),
        };
        match result {
            Ok(entries) => {
                dialog.entries = entries;
                dialog.search.clear();
                dialog.selected = None;
                dialog.mode = Mode::Browse;
                dialog.error = None;
                dialog.focus_input = true;
            }
            Err(error) => dialog.error = Some(format!("{error:#}")),
        }
    }
}

struct Target {
    kind: Kind,
    revision: u64,
    hash: blake3::Hash,
    range: Range<usize>,
    selected_code: bool,
}

impl Target {
    fn capture(ctx: &egui::Context, open: &ScriptDocument) -> Result<Self> {
        let cursors = egui::TextEdit::load_state(ctx, source_id(open, open.revision))
            .and_then(|state| state.cursor.char_range());
        let range = if let Some(cursors) = cursors {
            let chars = cursors.as_sorted_char_range();
            let byte =
                |index| char_to_byte(&open.text, index).context("The source selection changed");
            byte(chars.start.0)?..byte(chars.end.0)?
        } else {
            open.text.len()..open.text.len()
        };
        Ok(Self {
            kind: Kind::of(&open.id),
            revision: open.revision,
            hash: blake3::hash(open.text.as_bytes()),
            selected_code: !open.text[range.clone()].trim().is_empty(),
            range,
        })
    }

    fn check(&self, open: Option<&ScriptDocument>) -> Result<()> {
        self.source(open).map(|_| ())
    }

    fn source<'a>(&self, open: Option<&'a ScriptDocument>) -> Result<&'a ScriptDocument> {
        open.filter(|open| {
            open.revision == self.revision && blake3::hash(open.text.as_bytes()) == self.hash
        })
        .context("The source changed. Reopen Personal snippets to use its current selection.")
    }
}

enum Mode {
    Browse,
    Save(String),
    Delete(usize),
}

enum Action {
    Save(String),
    Insert(usize),
    Delete(usize),
    Back,
    Close,
}

struct Dialog {
    target: Target,
    entries: Vec<Snippet>,
    selected: Option<usize>,
    search: String,
    mode: Mode,
    focus_input: bool,
    error: Option<String>,
}

impl Dialog {
    fn new(target: Target, entries: Vec<Snippet>) -> Self {
        Self {
            target,
            entries,
            selected: None,
            search: String::new(),
            mode: Mode::Browse,
            focus_input: true,
            error: None,
        }
    }

    fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        let extent = ctx.content_rect().size();
        let response =
            egui::Modal::new(egui::Id::new("personal-script-snippets")).show(ctx, |ui| {
                ui.set_width((extent.x - 36.0).clamp(0.0, 480.0));
                ui.heading(format!("Personal snippets for {}", self.target.kind.name()));
                let action = match &mut self.mode {
                    Mode::Browse => self.browse(ui, extent.y),
                    Mode::Save(name) => {
                        let label = ui.label("Snippet name");
                        let input = ui
                            .add(egui::TextEdit::singleline(name).char_limit(MAX_NAME_CHARS))
                            .labelled_by(label.id);
                        if std::mem::take(&mut self.focus_input) {
                            input.request_focus();
                        }
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    !name.trim().is_empty(),
                                    egui::Button::new("Save snippet"),
                                )
                                .clicked()
                                || !name.trim().is_empty()
                                    && input.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                            {
                                Some(Action::Save(name.clone()))
                            } else {
                                ui.button("Back").clicked().then_some(Action::Back)
                            }
                        })
                        .inner
                    }
                    Mode::Delete(index) => {
                        let index = *index;
                        ui.label(format!(
                            "Delete {:?} from your personal library?",
                            self.entries[index].name
                        ));
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Delete snippet").clicked() {
                                Some(Action::Delete(index))
                            } else {
                                ui.button("Back").clicked().then_some(Action::Back)
                            }
                        })
                        .inner
                    }
                };
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                action
            });
        let close = response.should_close().then_some(Action::Close);
        response.inner.or(close)
    }

    fn browse(&mut self, ui: &mut egui::Ui, height: f32) -> Option<Action> {
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Search snippet names")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus_input) {
            search.request_focus();
        }
        let query = self.search.to_lowercase();
        let matches: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.language == self.target.kind && {
                    let name = entry.name.to_lowercase();
                    query.split_whitespace().all(|word| name.contains(word))
                }
            })
            .map(|(index, _)| index)
            .collect();
        self.selected = self
            .selected
            .filter(|index| matches.contains(index))
            .or_else(|| matches.first().copied());
        if matches.is_empty() {
            ui.weak(if query.trim().is_empty() {
                "No personal snippets for this language."
            } else {
                "No matching snippets."
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("personal-snippet-results")
                .max_height((height * 0.18).min(132.0))
                .show(ui, |ui| {
                    for index in matches {
                        if ui
                            .selectable_label(
                                self.selected == Some(index),
                                &self.entries[index].name,
                            )
                            .clicked()
                        {
                            self.selected = Some(index);
                            self.error = None;
                        }
                    }
                });
        }
        if let Some(index) = self.selected {
            egui::ScrollArea::both()
                .id_salt(("personal-snippet-preview", index))
                .max_height((height * 0.25).min(182.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&self.entries[index].source).monospace(),
                        )
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Insert snippet"))
                .clicked()
            {
                return self.selected.map(Action::Insert);
            }
            if ui
                .add_enabled(
                    self.target.selected_code,
                    egui::Button::new("Save selection…"),
                )
                .on_disabled_hover_text("Select source code before opening Personal snippets.")
                .clicked()
            {
                self.mode = Mode::Save(String::new());
                self.error = None;
                self.focus_input = true;
            }
            if let Some(index) = self.selected
                && ui.button("Delete…").clicked()
            {
                self.mode = Mode::Delete(index);
                self.error = None;
            }
            ui.button("Close").clicked().then_some(Action::Close)
        })
        .inner
    }
}
