use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Document, Editor, EditorApp, Layout, SAVE};
use crate::editor::ERROR;

pub(in crate::editor) struct SaveCopyDialog {
    path: String,
    focus: bool,
    error: Option<String>,
}

impl Editor {
    pub(in crate::editor) fn open_save_copy_dialog(&mut self) {
        self.save_copy_dialog = Some(SaveCopyDialog {
            path: self.save_path.clone(),
            focus: true,
            error: None,
        });
    }

    pub(in crate::editor) fn show_save_copy_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut draft) = self.save_copy_dialog.take() else {
            return false;
        };
        let response = egui::Modal::new(egui::Id::new("save-project-copy")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Save project copy");
            let label = ui.label("Manifest destination");
            let path = ui
                .add(egui::TextEdit::singleline(&mut draft.path).desired_width(440.0))
                .labelled_by(label.id);
            if std::mem::take(&mut draft.focus) {
                path.request_focus();
            }
            if let Some(error) = &draft.error {
                ui.colored_label(ERROR, error);
            }
            ui.horizontal(|ui| {
                let ready = !draft.path.trim().is_empty();
                let save = ui
                    .add_enabled(ready, egui::Button::new("Save copy"))
                    .clicked()
                    || (ready
                        && path.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
                save
            })
            .inner
        });
        if response.inner {
            let previous = std::mem::replace(&mut self.save_path, draft.path.clone());
            match self.invoke_action(super::SAVE_COPY, None) {
                Ok(()) => return true,
                Err(error) => {
                    self.save_path = previous;
                    draft.error = Some(format!("{error:#}"));
                }
            }
        }
        if !response.should_close() {
            self.save_copy_dialog = Some(draft);
        }
        true
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum Unsaved {
    #[default]
    Reject,
    Save,
    Discard,
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Open,
    SaveAs,
}

pub(super) struct Dialog {
    operation: Operation,
    path: String,
    recent: Option<PathBuf>,
    error: Option<String>,
}

impl EditorApp {
    pub(super) fn record_recent_project(&mut self) {
        if let Some(document) = &self.editor.document {
            self.recent_projects
                .record(document, &self.editor.session.project().title);
        }
    }

    pub(in crate::editor) fn inspect_recent_projects(&self) -> Value {
        json!({
            "projects": self.recent_projects.projects().iter()
                .map(|entry| json!({"path": entry.path, "title": entry.title}))
                .collect::<Vec<_>>(),
            "warning": self.recent_projects.warning(),
        })
    }

    pub(in crate::editor) fn open_recent_project(
        &mut self,
        path: &Path,
        unsaved: Unsaved,
    ) -> Result<()> {
        ensure!(
            self.recent_projects
                .projects()
                .iter()
                .any(|entry| entry.path == path),
            "Path is not a recorded recent project"
        );
        let metadata = std::fs::metadata(path)
            .with_context(|| format!("Inspect recent project {}", path.display()))?;
        ensure!(
            metadata.is_file(),
            "Recent project manifest is no longer a file"
        );
        self.open_document(path, unsaved)
    }

    pub(in crate::editor) fn remove_missing_recent_projects(&mut self) {
        self.recent_projects.remove_missing();
    }

    pub(super) fn recent_projects_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Recent Projects", |ui| {
            let mut selected: Option<PathBuf> = None;
            let projects = self.recent_projects.projects();
            if projects.is_empty() {
                ui.weak("No recent projects");
            }
            for entry in projects {
                let filename = entry.path.file_name().unwrap_or_default().to_string_lossy();
                if ui
                    .button(format!("{} · {filename}", entry.title))
                    .on_hover_text(entry.path.display().to_string())
                    .clicked()
                {
                    selected = Some(entry.path.clone());
                }
            }
            if !projects.is_empty() {
                ui.separator();
                if ui.button("Remove missing entries").clicked() {
                    self.remove_missing_recent_projects();
                }
            }
            if let Some(warning) = self.recent_projects.warning() {
                ui.colored_label(ERROR, warning);
            }
            if let Some(path) = selected {
                self.select_recent_project(&path);
                ui.close();
            }
        });
    }

    fn select_recent_project(&mut self, path: &Path) {
        let error = if self.editor.session.is_dirty() {
            None
        } else {
            match self.open_recent_project(path, Unsaved::Reject) {
                Ok(()) => return,
                Err(error) => Some(format!("{error:#}")),
            }
        };
        self.document_dialog = Some(Dialog {
            operation: Operation::Open,
            path: String::new(),
            recent: Some(path.to_owned()),
            error,
        });
    }

    pub(in crate::editor) fn open_document(&mut self, path: &Path, unsaved: Unsaved) -> Result<()> {
        self.editor.ensure_editing()?;
        ensure!(
            !self.editor.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let dirty = self.editor.session.is_dirty();
        ensure!(
            !dirty || unsaved != Unsaved::Reject,
            "Save or discard the current edits before opening another document"
        );

        let (mut document, mut session) = Document::load(path)?;
        let current = self.editor.document.as_ref();
        let same_source = current.is_some_and(|open| open.same_source(&document));
        let same_root = current
            .is_some_and(|open| open.project_root_identity() == document.project_root_identity());
        self.layout.save_if_changed()?;
        if dirty && unsaved == Unsaved::Save {
            self.editor.invoke_action(SAVE, None)?;
            self.record_recent_project();
            if same_source && same_root {
                return Ok(());
            }
            if same_source {
                (document, session) = Document::load(path)?;
            }
        }
        let root = document.root().to_path_buf();
        let mut editor = Editor::open_session(
            session,
            &root,
            self.editor.render_state.clone(),
            self.editor.assets.repaint_context(),
        );
        editor.document = Some(document);
        let (layout, error) = Layout::load(&root);
        if let Some(error) = error {
            editor.error = Some(format!("Default layout restored: {error:#}"));
        }
        editor.play.audio = std::mem::take(&mut self.editor.play.audio);
        self.close_tool_windows();
        self.layout = layout;
        self.editor = editor;
        self.scene_run_dialog = None;
        self.sync_extension_panels();
        self.viewport_focused = false;
        self.record_recent_project();
        Ok(())
    }

    pub(in crate::editor) fn save_document_as(&mut self, path: &Path) -> Result<()> {
        self.editor.ensure_editing()?;
        let document = self
            .editor
            .document
            .as_mut()
            .context("No document is open")?;
        document.save_as(&mut self.editor.session, path)?;
        self.scene_run_dialog = None;
        self.editor.status = format!("Saved {}", document.path().display());
        self.editor.error = None;
        self.record_recent_project();
        Ok(())
    }

    pub(super) fn show_document_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.document_dialog.take() else {
            return;
        };
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("editor-document-dialog")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(match dialog.operation {
                Operation::Open => "Open project",
                Operation::SaveAs => "Save project as",
            });
            if let Some(path) = &dialog.recent {
                ui.label(path.display().to_string());
            } else {
                ui.label(match dialog.operation {
                    Operation::Open => "Project directory or manifest",
                    Operation::SaveAs => "New manifest in the current project directory",
                });
                ui.add(egui::TextEdit::singleline(&mut dialog.path).desired_width(f32::INFINITY));
            }
            let dirty = self.editor.session.is_dirty();
            if dirty && matches!(dialog.operation, Operation::Open) {
                ui.label("The current project has unsaved edits.");
            }
            if let Some(error) = &dialog.error {
                ui.colored_label(ERROR, error);
            }
            ui.horizontal(|ui| {
                let ready = dialog.recent.is_some() || !dialog.path.trim().is_empty();
                let mut run = |unsaved| {
                    let path = Path::new(&dialog.path);
                    let result = match (dialog.operation, dialog.recent.as_deref()) {
                        (Operation::Open, Some(path)) => self.open_recent_project(path, unsaved),
                        (Operation::Open, None) => self.open_document(path, unsaved),
                        (Operation::SaveAs, _) => self.save_document_as(path),
                    };
                    match result {
                        Ok(()) => close = true,
                        Err(error) => dialog.error = Some(format!("{error:#}")),
                    }
                };
                match dialog.operation {
                    Operation::Open if dirty => {
                        if ui
                            .add_enabled(ready, egui::Button::new("Save and open"))
                            .clicked()
                        {
                            run(Unsaved::Save);
                        }
                        if ui
                            .add_enabled(ready, egui::Button::new("Discard and open"))
                            .clicked()
                        {
                            run(Unsaved::Discard);
                        }
                    }
                    _ => {
                        let label = if matches!(dialog.operation, Operation::Open) {
                            "Open"
                        } else {
                            "Save"
                        };
                        if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
                            run(Unsaved::Reject);
                        }
                    }
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if !close && !response.should_close() {
            self.document_dialog = Some(dialog);
        }
    }

    pub(super) fn start_document_dialog(&mut self, operation: Operation) {
        self.document_dialog = Some(Dialog {
            operation,
            path: match operation {
                Operation::Open => String::new(),
                Operation::SaveAs => self.editor.save_path.clone(),
            },
            recent: None,
            error: None,
        });
    }
}
