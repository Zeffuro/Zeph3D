use std::{
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::{
    AssetBrowser, ScriptDocument, ScriptEditor, ScriptFile,
    files::{Kind, project_path},
    language::{Language, source_id},
};
use transaction::{Batch, Snapshot, document_file};

mod preview;
mod transaction;

const MAX_HISTORY: usize = 8;
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Rename {
    dialog: Option<Dialog>,
    undo: Vec<Batch>,
    redo: Vec<Batch>,
}

struct Dialog {
    origin: ScriptFile,
    revision: u64,
    cursor: usize,
    name: String,
    focus: bool,
    error: Option<String>,
    stage: Stage,
}

enum Stage {
    Name,
    Waiting {
        snapshot: Snapshot,
        deadline: Instant,
    },
    Review {
        snapshot: Snapshot,
        batch: Batch,
    },
}

enum Action {
    Preview,
    Apply,
    Close,
}

impl ScriptEditor {
    pub(super) fn begin_rename(&mut self, ctx: &egui::Context) {
        let Some(index) = self.active else { return };
        let open = &self.documents[index];
        if !self.can_start_rename() {
            self.error =
                Some("Start language tools and wait for them to recognize this source.".into());
            return;
        }
        let id = source_id(open, open.revision);
        let caret = egui::TextEdit::load_state(ctx, id)
            .and_then(|state| state.cursor.char_range())
            .and_then(|range| character_byte(&open.text, usize::from(range.primary.index)));
        let Some((cursor, name)) = caret.and_then(|byte| identifier_at(&open.text, byte)) else {
            self.error = Some("Place the caret on the symbol you want to rename.".into());
            return;
        };
        self.rename.dialog = Some(Dialog {
            origin: document_file(open),
            revision: open.revision,
            cursor,
            name: name.into(),
            focus: true,
            error: None,
            stage: Stage::Name,
        });
        ctx.request_repaint();
    }

    pub(super) fn can_start_rename(&self) -> bool {
        self.active.is_some_and(|index| {
            let open = &self.documents[index];
            match Kind::of(&open.id) {
                Kind::Luau => self.language.can_rename(&open.text),
                Kind::Rust => self.rust_language.can_rename(&open.text),
                Kind::Wgsl => false,
            }
        })
    }

    pub(super) fn rename_history_available(&self, forward: bool) -> bool {
        let stack = if forward {
            &self.rename.redo
        } else {
            &self.rename.undo
        };
        self.active
            .and_then(|index| stack.last().map(|batch| (index, batch)))
            .is_some_and(|(index, batch)| {
                batch.contains(&self.documents[index]) && batch.buffers_match(self, forward)
            })
    }

    pub(super) fn rename_history_step(&mut self, assets: &AssetBrowser, forward: bool) {
        let source = if forward {
            &mut self.rename.redo
        } else {
            &mut self.rename.undo
        };
        let Some(mut batch) = source.pop() else {
            return;
        };
        self.error = batch
            .apply(self, assets, forward)
            .err()
            .map(|error| error.to_string());
        let succeeded = self.error.is_none();
        let list = if succeeded == forward {
            &mut self.rename.undo
        } else {
            &mut self.rename.redo
        };
        list.push(batch);
    }

    pub(super) fn rename_history_shortcut(&mut self, ui: &mut egui::Ui, assets: &AssetBrowser) {
        let Some(index) = self.active else { return };
        let open = &self.documents[index];
        if self.rename.dialog.is_some()
            || !ui.memory(|m| m.has_focus(source_id(open, open.revision)))
        {
            return;
        }
        let (undo_available, redo_available) = (
            self.rename_history_available(false),
            self.rename_history_available(true),
        );
        let action = ui.input_mut(|input| {
            let (index, forward) = input.events.iter().enumerate().find_map(|(index, event)| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    ..
                } = event
                else {
                    return None;
                };
                let forward = history_direction(*key, *modifiers)?;
                (if forward {
                    redo_available
                } else {
                    undo_available
                })
                .then_some((index, forward))
            })?;
            input.events.remove(index);
            Some(forward)
        });
        if let Some(forward) = action {
            self.rename_history_step(assets, forward);
        }
    }

    pub(super) fn show_rename(
        &mut self,
        ctx: &egui::Context,
        assets: &AssetBrowser,
        root: Option<&Path>,
    ) {
        let (Some(mut dialog), Some(root)) = (self.rename.dialog.take(), root) else {
            return;
        };
        let luau = Kind::of(&dialog.origin.id) == Kind::Luau;
        if !self
            .active
            .is_some_and(|index| dialog.matches(&self.documents[index]))
        {
            self.rename_language(luau).cancel_rename();
            return;
        }
        if let Stage::Waiting { snapshot, deadline } = &dialog.stage {
            let language = self.rename_language(luau);
            if let Some(result) = language.take_rename() {
                match result.and_then(|edits| snapshot.preview(self, assets, edits)) {
                    Ok(batch) => {
                        if let Stage::Waiting { snapshot, .. } =
                            std::mem::replace(&mut dialog.stage, Stage::Name)
                        {
                            dialog.stage = Stage::Review { snapshot, batch };
                        }
                    }
                    Err(error) => dialog.failed(error),
                }
            } else if Instant::now() >= *deadline || !language.rename_pending() {
                language.cancel_rename();
                dialog.failed("The language tools did not return a rename. Try again after checking the source.");
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }

        match dialog.show(ctx, root) {
            Some(Action::Close) => {
                self.rename_language(luau).cancel_rename();
                self.focus_source = true;
                return;
            }
            Some(Action::Preview) => match self.request_rename(ctx, assets, root, &dialog, luau) {
                Ok(snapshot) => {
                    dialog.stage = Stage::Waiting {
                        snapshot,
                        deadline: Instant::now() + RESPONSE_TIMEOUT,
                    };
                }
                Err(error) => dialog.failed(error),
            },
            Some(Action::Apply) => {
                if let Stage::Review {
                    snapshot,
                    mut batch,
                } = std::mem::replace(&mut dialog.stage, Stage::Name)
                {
                    match snapshot
                        .validate(self, assets)
                        .and_then(|()| batch.apply(self, assets, true))
                    {
                        Ok(()) => {
                            if self.rename.undo.len() == MAX_HISTORY {
                                self.rename.undo.remove(0);
                            }
                            self.rename.undo.push(batch);
                            self.rename.redo.clear();
                            self.error = None;
                            return;
                        }
                        Err(error) => dialog.failed(error),
                    }
                }
            }
            None => {}
        }
        self.rename.dialog = Some(dialog);
    }

    fn request_rename(
        &mut self,
        ctx: &egui::Context,
        assets: &AssetBrowser,
        root: &Path,
        dialog: &Dialog,
        luau: bool,
    ) -> Result<Snapshot> {
        let index = self
            .active
            .context("Open a source file to rename a symbol")?;
        let open = &self.documents[index];
        ensure!(
            dialog.matches(open),
            "The source tab changed. Start the rename again."
        );
        let name = dialog.name.trim();
        let old = identifier_at(&open.text, dialog.cursor)
            .context("The symbol changed")?
            .1;
        ensure!(
            !name.is_empty() && name != old && !name.chars().any(char::is_whitespace),
            "Enter a different symbol name without spaces."
        );
        ensure!(
            !luau || Language::valid_luau_rename_name(name),
            "Enter a Luau identifier that is not a reserved word."
        );
        let inputs = Snapshot::capture(self, assets, root, dialog.origin.clone())?;
        let language = self.rename_language(luau);
        language.rename_at(dialog.cursor, name.into(), inputs.peers.into_iter(), ctx);
        ensure!(
            language.rename_pending(),
            "Language tools are unavailable for this source."
        );
        Ok(inputs.snapshot)
    }

    fn rename_language(&mut self, luau: bool) -> &mut Language {
        if luau {
            &mut self.language
        } else {
            &mut self.rust_language
        }
    }
}

impl Dialog {
    fn matches(&self, open: &ScriptDocument) -> bool {
        self.revision == open.revision && self.origin == document_file(open)
    }

    fn failed(&mut self, error: impl std::fmt::Display) {
        self.error = Some(error.to_string());
        self.stage = Stage::Name;
        self.focus = true;
    }

    fn show(&mut self, ctx: &egui::Context, root: &Path) -> Option<Action> {
        let dialog_id = egui::Id::new("rename-script-symbol");
        let modal = egui::Modal::new(dialog_id).show(ctx, |ui| {
            ui.heading("Rename Symbol");
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            match &self.stage {
                Stage::Name => {
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut self.name)
                            .id(dialog_id.with("name"))
                            .hint_text("New name")
                            .desired_width(300.0)
                            .char_limit(128),
                    );
                    if std::mem::take(&mut self.focus) {
                        input.request_focus();
                        let mut state =
                            egui::TextEdit::load_state(ctx, input.id).unwrap_or_default();
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(self.name.chars().count()),
                            )));
                        state.store(ctx, input.id);
                    }
                    if input.changed() {
                        self.error = None;
                    }
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| buttons(ui, "Preview", Action::Preview, enter))
                        .inner
                }
                Stage::Waiting { .. } => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Finding symbol references…");
                    });
                    ui.button("Cancel").clicked().then_some(Action::Close)
                }
                Stage::Review { batch, .. } => {
                    show_preview(ui, root, batch);
                    ui.horizontal(|ui| buttons(ui, "Apply Rename", Action::Apply, false))
                        .inner
                }
            }
        });
        if modal.should_close() {
            Some(Action::Close)
        } else {
            modal.inner
        }
    }
}

fn buttons(ui: &mut egui::Ui, primary: &str, action: Action, enter: bool) -> Option<Action> {
    let apply = ui.button(primary).clicked() || enter;
    if ui.button("Cancel").clicked() {
        Some(Action::Close)
    } else {
        apply.then_some(action)
    }
}

fn show_preview(ui: &mut egui::Ui, root: &Path, batch: &Batch) {
    let edits: usize = batch
        .changes
        .iter()
        .map(|change| change.preview.edits)
        .sum();
    ui.label(format!(
        "{edits} edits across {} source files",
        batch.changes.len()
    ));
    ui.weak("Apply opens the edited buffers. Save All writes them to disk.");
    let available = ui.ctx().content_rect().size();
    let width = (available.x - 64.0).clamp(200.0, 660.0);
    egui::ScrollArea::both()
        .max_width(width)
        .max_height((available.y * 0.55).min(390.0))
        .show(ui, |ui| {
            ui.set_min_width(width);
            for change in &batch.changes {
                ui.strong(project_path(&change.path, Some(root)));
                for hunk in &change.preview.hunks {
                    ui.monospace(format!("− {:>4}  {}", hunk.before_line, hunk.before));
                    ui.monospace(format!("+ {:>4}  {}", hunk.after_line, hunk.after));
                }
                ui.separator();
            }
        });
}

fn character_byte(text: &str, index: usize) -> Option<usize> {
    let mut chars = text.char_indices();
    chars
        .nth(index)
        .map(|(byte, _)| byte)
        .or_else(|| (text.chars().count() == index).then_some(text.len()))
}

fn history_direction(key: egui::Key, modifiers: egui::Modifiers) -> Option<bool> {
    if !modifiers.command || modifiers.alt {
        return None;
    }
    match key {
        egui::Key::Z => Some(modifiers.shift),
        egui::Key::Y if !modifiers.shift => Some(true),
        _ => None,
    }
}

fn identifier_at(text: &str, byte: usize) -> Option<(usize, &str)> {
    let (left, right) = (text.get(..byte)?, text.get(byte..)?);
    let identifier = |value: char| value == '_' || value.is_alphanumeric();
    let start = left
        .char_indices()
        .rev()
        .take_while(|&(_, ch)| identifier(ch))
        .last()
        .map_or(byte, |(pos, _)| pos);
    let end = byte
        + right
            .find(|ch: char| !identifier(ch))
            .unwrap_or(right.len());
    (start < end).then(|| (if byte == end { start } else { byte }, &text[start..end]))
}
