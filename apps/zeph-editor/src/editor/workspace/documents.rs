use std::path::{Path, PathBuf};

use crate::preview::PreparedPreview;
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use zeph_render::editing::EditSession;

use super::{
    Document, Editor, EditorApp, Layout, SAVE,
    startup::{
        ProjectActivity, ProjectLoad, check_recent_manifest,
        project::{NewProject, path_from_field},
        take_project_drop,
    },
};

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
                ui.colored_label(ui.visuals().error_fg_color, error);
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
            match self.invoke_action(crate::editor::actions::SAVE_COPY, None) {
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
    New,
    Open,
    Close,
    SaveAs,
}

pub(super) struct Dialog {
    operation: Operation,
    path: String,
    selected: Option<OpenSelection>,
    new_project: NewProject,
    confirm_new: bool,
    error: Option<String>,
}

struct OpenSelection {
    path: PathBuf,
    recent: bool,
}

pub(super) struct DocumentOpen {
    load: ProjectLoad,
    unsaved: Unsaved,
}

enum DocumentSwitch {
    Replace,
    Keep,
    Reload,
}

impl EditorApp {
    pub(super) fn has_unsaved_changes(&self) -> bool {
        self.editor.session.is_dirty() || self.editor.script_editor.is_dirty()
    }

    pub(super) fn save_changes(&mut self) -> Result<()> {
        self.editor.save_script_edits()?;
        if self.editor.session.is_dirty() {
            self.editor.invoke_action(SAVE, None)?;
            self.record_recent_project();
        }
        Ok(())
    }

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
        self.check_recorded_project(path)?;
        check_recent_manifest(path)?;
        self.open_document(path, unsaved)
    }

    fn check_recorded_project(&self, path: &Path) -> Result<()> {
        ensure!(
            self.recent_projects
                .projects()
                .iter()
                .any(|entry| entry.path == path),
            "Path is not a recorded recent project"
        );
        Ok(())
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
                    .button(format!("{} ({filename})", entry.title))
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
                ui.colored_label(ui.visuals().error_fg_color, warning);
            }
            if let Some(path) = selected {
                self.select_recent_project(ui.ctx(), path);
                ui.close();
            }
        });
    }

    fn select_recent_project(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.select_project(ctx, OpenSelection { path, recent: true });
    }

    pub(super) fn open_dropped_project(&mut self, ctx: &egui::Context) {
        if self.document_dialog.is_none()
            && !self.confirm_close
            && !self.help.is_open()
            && let Some(path) = take_project_drop(ctx)
        {
            self.select_project(
                ctx,
                OpenSelection {
                    path,
                    recent: false,
                },
            );
        }
    }

    fn select_project(&mut self, ctx: &egui::Context, selected: OpenSelection) {
        let error = (!self.has_unsaved_changes())
            .then(|| {
                self.start_document_open(ctx, &selected.path, selected.recent, Unsaved::Reject)
            })
            .and_then(Result::err)
            .map(|error| format!("{error:#}"));
        self.document_dialog = Some(Dialog {
            operation: Operation::Open,
            path: String::new(),
            selected: Some(selected),
            new_project: NewProject::default(),
            confirm_new: false,
            error,
        });
    }

    pub(in crate::editor) fn open_document(&mut self, path: &Path, unsaved: Unsaved) -> Result<()> {
        self.allow_open_document(unsaved)?;
        let (document, session) = Document::load(path)?;
        match self.prepare_document_switch(&document, unsaved)? {
            DocumentSwitch::Keep => return Ok(()),
            DocumentSwitch::Replace => self.replace_document(document, session),
            DocumentSwitch::Reload => {
                let (document, session) = Document::load(path)?;
                self.replace_document(document, session);
            }
        }
        Ok(())
    }

    fn allow_open_document(&self, unsaved: Unsaved) -> Result<()> {
        self.editor.ensure_editing()?;
        ensure!(
            !self.editor.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        ensure!(
            !self.has_unsaved_changes() || unsaved != Unsaved::Reject,
            "Save or discard the current edits before opening another document"
        );
        Ok(())
    }

    fn prepare_document_switch(
        &mut self,
        document: &Document,
        unsaved: Unsaved,
    ) -> Result<DocumentSwitch> {
        self.layout.save_if_changed()?;
        if !self.has_unsaved_changes() || unsaved != Unsaved::Save {
            if unsaved == Unsaved::Discard {
                self.editor.discard_session_recovery()?;
            }
            return Ok(DocumentSwitch::Replace);
        }
        self.save_changes()?;
        Ok(match self.editor.document.as_ref() {
            Some(open) if open.same_source(document) => {
                if open.project_root_identity() == document.project_root_identity() {
                    DocumentSwitch::Keep
                } else {
                    DocumentSwitch::Reload
                }
            }
            _ => DocumentSwitch::Replace,
        })
    }

    fn start_document_open(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        recent: bool,
        unsaved: Unsaved,
    ) -> Result<()> {
        if recent {
            self.check_recorded_project(path)?;
        }
        self.allow_open_document(unsaved)?;
        self.document_open = Some(DocumentOpen {
            load: ProjectLoad::start(
                ctx,
                path.to_owned(),
                recent,
                self.editor.render_state.as_ref(),
            )?,
            unsaved,
        });
        self.editor.navigation.abandon_capture();
        Ok(())
    }

    pub(super) fn poll_document_open(&mut self, ctx: &egui::Context) {
        let Some(result) = self
            .document_open
            .as_ref()
            .and_then(|pending| pending.load.poll(ctx))
        else {
            return;
        };
        let pending = self.document_open.take().expect("project load is pending");
        let opened = result.and_then(|opening| {
            let document = opening.document;
            match self.prepare_document_switch(&document, pending.unsaved)? {
                DocumentSwitch::Keep => {}
                DocumentSwitch::Replace => {
                    self.replace_document(document, opening.session);
                    self.stage_opened_viewport(opening.preview);
                }
                DocumentSwitch::Reload => {
                    self.start_document_open(ctx, document.path(), false, Unsaved::Reject)?;
                }
            }
            Ok(())
        });
        match opened {
            Ok(()) if self.document_open.is_none() => self.document_dialog = None,
            Err(error) => {
                let error = format!("Open project: {error:#}");
                if let Some(dialog) = &mut self.document_dialog {
                    dialog.error = Some(error);
                } else {
                    self.editor.error = Some(error);
                }
            }
            Ok(()) => {}
        }
        ctx.request_repaint();
    }

    pub(super) fn stage_opened_viewport(&mut self, prepared: Option<PreparedPreview>) {
        if self.layout.panel_active(super::Panel::Viewport)
            && let Some(state) = self.editor.render_state.as_ref()
        {
            if let Some(preview) = prepared
                && preview.anti_aliasing() == self.editor.preview_spatial_aa()
            {
                self.editor.preview = Some(preview.bind(state));
                self.editor.restart_preview = None;
            } else {
                self.project_viewport = self
                    .editor
                    .document
                    .as_ref()
                    .map(|document| ProjectActivity::new(document.path().to_owned()));
            }
        }
    }

    pub(super) fn show_project_opening(&mut self, ui: &mut egui::Ui) -> bool {
        if let Some(pending) = &mut self.document_open {
            pending.load.show(ui);
        } else if let Some(activity) = &mut self.project_viewport {
            if activity.shown(ui.ctx()) {
                self.project_viewport = None;
                return false;
            }
            activity.show(ui, "Preparing viewport");
        } else {
            return false;
        }
        true
    }

    fn replace_document(&mut self, document: Document, session: EditSession) {
        let root = document.root().to_path_buf();
        let mut editor = Editor::open_session(
            session,
            &root,
            self.editor.render_state.clone(),
            self.editor.assets.repaint_context(),
        );
        editor.document = Some(document);
        #[cfg(feature = "wasm")]
        editor.set_rust_state_directory(self.recent_projects.state_directory().map(Path::to_owned));
        editor.set_script_snippet_directory(self.recent_projects.state_directory());
        editor.load_scene_view(self.recent_projects.state_directory());
        editor.load_recovery(self.recent_projects.state_directory());
        let (layout, error) = Layout::load(&root);
        if let Some(error) = error {
            editor.error = Some(format!("Default layout restored: {error:#}"));
        }
        editor.play.audio = std::mem::take(&mut self.editor.play.audio);
        self.close_tool_windows();
        self.exporter.reset_form();
        self.source_control = Default::default();
        self.search = Default::default();
        self.layout = layout;
        self.editor = editor;
        #[cfg(target_os = "linux")]
        self.editor.invalidate_wayland_file_drops();
        self.project_viewport = None;
        self.scene_run_dialog = None;
        self.sync_extension_panels();
        self.viewport_focused = false;
        self.record_recent_project();
    }

    fn allow_leaving_project(&self, unsaved: Unsaved) -> Result<()> {
        self.editor.ensure_editing()?;
        ensure!(
            !self.editor.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        ensure!(
            !self.exporter.is_busy() && !self.close_after_export,
            "Wait for the export job to finish or cancel it first"
        );
        ensure!(
            !self.has_unsaved_changes() || unsaved != Unsaved::Reject,
            "Save or discard the current edits first"
        );
        Ok(())
    }

    fn save_before_leaving(&mut self, unsaved: Unsaved) -> Result<()> {
        self.layout.save_if_changed()?;
        if unsaved == Unsaved::Save {
            self.save_changes()?;
        } else if unsaved == Unsaved::Discard {
            self.editor.discard_session_recovery()?;
        }
        Ok(())
    }

    fn create_document(&mut self, draft: &NewProject, unsaved: Unsaved) -> Result<()> {
        self.allow_leaving_project(unsaved)?;
        let (document, session) = draft.create_after(|| self.save_before_leaving(unsaved))?;
        self.recent_projects.record_creation(&document);
        self.replace_document(document, session);
        Ok(())
    }

    fn close_project(&mut self, unsaved: Unsaved) -> Result<()> {
        self.allow_leaving_project(unsaved)?;
        self.save_before_leaving(unsaved)?;
        self.close_tool_windows();
        self.source_control = Default::default();
        self.editor.navigation.abandon_capture();
        self.return_to_projects = true;
        Ok(())
    }

    pub(super) fn start_close_project(&mut self) {
        self.editor.cancel_gesture();
        if self.has_unsaved_changes() {
            self.start_document_dialog(Operation::Close);
        } else if let Err(error) = self.close_project(Unsaved::Reject) {
            self.editor.error = Some(format!("Close project: {error:#}"));
        }
    }

    pub(in crate::editor) fn save_document_as(&mut self, path: &Path) -> Result<()> {
        self.editor.ensure_editing()?;
        let document = self
            .editor
            .document
            .as_mut()
            .context("No document is open")?;
        #[cfg(target_os = "linux")]
        let old_manifest = document.path().to_owned();
        document.save_as(&mut self.editor.session, path)?;
        #[cfg(target_os = "linux")]
        let changed_manifest = document.path() != old_manifest;
        self.scene_run_dialog = None;
        self.editor.status = format!("Saved {}", document.path().display());
        #[cfg(target_os = "linux")]
        if changed_manifest {
            self.editor.invalidate_wayland_file_drops();
        }
        self.editor.error = None;
        let recovery = self.editor.discard_session_recovery();
        self.editor
            .load_recovery(self.recent_projects.state_directory());
        if let Err(error) = recovery {
            self.editor.error = Some(format!("Project saved. Retire recovery copy: {error:#}"));
        }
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
                Operation::New if dialog.confirm_new => "Unsaved changes",
                Operation::New => "New project",
                Operation::Open => "Open project",
                Operation::Close => "Close project",
                Operation::SaveAs => "Save project as",
            });
            let dirty = self.has_unsaved_changes();
            let submit = !dialog.confirm_new && dialog.show_fields(ui);
            let ask_unsaved = dirty
                && !matches!(dialog.operation, Operation::SaveAs)
                && (!matches!(dialog.operation, Operation::New) || dialog.confirm_new);
            if ask_unsaved {
                ui.label("The current project has unsaved edits.");
            }
            if let Some(error) = &dialog.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                let ready = dialog.ready();
                let actions = dialog.operation.actions(ask_unsaved);
                for (label, unsaved) in actions {
                    let clicked = ui.add_enabled(ready, egui::Button::new(*label)).clicked();
                    if !(ready && (clicked || submit)) {
                        continue;
                    }
                    let result = if matches!(dialog.operation, Operation::New)
                        && !dialog.confirm_new
                    {
                        match dialog.request_new(dirty) {
                            Ok(Some(unsaved)) => self.apply_document_dialog(ctx, &dialog, unsaved),
                            Ok(None) => continue,
                            Err(error) => Err(error),
                        }
                    } else {
                        self.apply_document_dialog(ctx, &dialog, *unsaved)
                    };
                    match result {
                        Ok(()) => close = true,
                        Err(error) => dialog.error = Some(format!("{error:#}")),
                    }
                }
                if dialog.confirm_new {
                    if ui.button("Back").clicked() {
                        dialog.confirm_new = false;
                        dialog.error = None;
                    }
                } else if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if self.document_open.is_some() || (!close && !response.should_close()) {
            self.document_dialog = Some(dialog);
        }
    }

    fn apply_document_dialog(
        &mut self,
        ctx: &egui::Context,
        dialog: &Dialog,
        unsaved: Unsaved,
    ) -> Result<()> {
        match dialog.operation {
            Operation::New => self.create_document(&dialog.new_project, unsaved),
            Operation::Close => self.close_project(unsaved),
            Operation::Open => {
                if let Some(selected) = &dialog.selected {
                    self.start_document_open(ctx, &selected.path, selected.recent, unsaved)
                } else {
                    self.start_document_open(ctx, dialog.path()?, false, unsaved)
                }
            }
            Operation::SaveAs => self.save_document_as(dialog.path()?),
        }
    }

    pub(super) fn start_document_dialog(&mut self, operation: Operation) {
        self.document_dialog = Some(self.document_dialog_for(operation));
    }

    pub(super) fn start_paper_grove_dialog(&mut self) {
        let mut dialog = self.document_dialog_for(Operation::New);
        dialog.new_project.choose_paper_grove();
        self.document_dialog = Some(dialog);
    }

    fn document_dialog_for(&self, operation: Operation) -> Dialog {
        Dialog {
            operation,
            path: match operation {
                Operation::SaveAs => self.editor.save_path.clone(),
                _ => String::new(),
            },
            selected: None,
            new_project: match operation {
                Operation::New => NewProject::in_parent(self.recent_projects.new_project_parent()),
                _ => NewProject::default(),
            },
            confirm_new: false,
            error: None,
        }
    }
}

impl Dialog {
    fn request_new(&mut self, dirty: bool) -> Result<Option<Unsaved>> {
        self.new_project.validate()?;
        self.error = None;
        self.confirm_new = dirty;
        Ok((!dirty).then_some(Unsaved::Reject))
    }

    fn show_fields(&mut self, ui: &mut egui::Ui) -> bool {
        let label = match self.operation {
            Operation::New => {
                return self.new_project.fields(ui, &mut self.error);
            }
            Operation::Open => "Project directory or manifest",
            Operation::Close => return false,
            Operation::SaveAs => "New manifest in the current project directory",
        };
        if let Some(selected) = &self.selected {
            ui.label(selected.path.display().to_string());
            return false;
        }
        let label = ui.label(label);
        ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(f32::INFINITY))
            .labelled_by(label.id);
        #[cfg(windows)]
        if matches!(self.operation, Operation::Open) && ui.button("Browse…").clicked() {
            match crate::platform::browse_project() {
                Ok(Some(path)) => self.path = path.display().to_string(),
                Ok(None) => {}
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        false
    }

    fn ready(&self) -> bool {
        match self.operation {
            Operation::New => self.new_project.ready(),
            Operation::Close => true,
            _ => self.selected.is_some() || path_from_field(&self.path).is_some(),
        }
    }

    fn path(&self) -> Result<&Path> {
        path_from_field(&self.path).context("Enter a project path")
    }
}

impl Operation {
    fn actions(self, dirty: bool) -> &'static [(&'static str, Unsaved)] {
        match self {
            Self::New if dirty => &[
                ("Save and create", Unsaved::Save),
                ("Discard and create", Unsaved::Discard),
            ],
            Self::Open if dirty => &[
                ("Save and open", Unsaved::Save),
                ("Discard and open", Unsaved::Discard),
            ],
            Self::Close if dirty => &[
                ("Save and close", Unsaved::Save),
                ("Discard and close", Unsaved::Discard),
            ],
            Self::New => &[("Create project", Unsaved::Reject)],
            Self::Open => &[("Open", Unsaved::Reject)],
            Self::Close => &[("Close project", Unsaved::Reject)],
            Self::SaveAs => &[("Save", Unsaved::Reject)],
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };

    use zeph_render::editing::EditCommand;

    use super::*;
    use crate::editor::workspace::recents::RecentProjects;

    const MANIFEST: &[u8] = br#"{
        "version":1,"title":"Project","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
    }"#;

    fn project(root: &Path) -> Result<EditorApp> {
        fs::write(root.join("project.json"), MANIFEST)?;
        let (document, session) = Document::load(root)?;
        let mut editor = Editor::from_session(session, root, None);
        editor.document = Some(document);
        let mut app = EditorApp::from_editor(editor, root, None);
        app.editor.session.execute(EditCommand::SetProjectTitle {
            title: "Edited".into(),
        })?;
        Ok(app)
    }

    fn finish_open(app: &mut EditorApp, ctx: &egui::Context) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.document_open.is_some() {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.poll_document_open(ui.ctx());
                app.show_project_opening(ui);
            });
            ensure!(Instant::now() < deadline, "Project load did not finish");
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    #[test]
    fn background_open_failure_keeps_dirty_project_unsaved() -> Result<()> {
        let current = tempfile::tempdir()?;
        let destination = tempfile::tempdir()?;
        let path = destination.path().join("project.json");
        let manifest = std::str::from_utf8(MANIFEST)?.replace(
            r#""geometry""#,
            r#""runtime_ui":{"document":"ui/missing","font":"texture/missing-font"},"geometry""#,
        );
        EditSession::read_manifest(manifest.as_bytes())?;
        fs::write(&path, manifest)?;

        let mut app = project(current.path())?;
        let ctx = egui::Context::default();
        app.start_document_dialog(Operation::Open);
        let mut dialog = app.document_dialog.take().unwrap();
        dialog.path = path.display().to_string();
        app.apply_document_dialog(&ctx, &dialog, Unsaved::Save)?;
        app.document_dialog = Some(dialog);
        finish_open(&mut app, &ctx)?;

        assert!(app.editor.session.is_dirty());
        assert_eq!(app.editor.session.project().title, "Edited");
        assert_eq!(fs::read(current.path().join("project.json"))?, MANIFEST);
        assert!(
            app.document_dialog
                .unwrap()
                .error
                .unwrap()
                .contains("missing-font")
        );
        assert_eq!(app.recent_projects.projects().len(), 1);
        Ok(())
    }

    #[test]
    fn background_open_recent_can_discard_and_switch() -> Result<()> {
        let current = tempfile::tempdir()?;
        let destination = tempfile::tempdir()?;
        let path = destination.path().join("project.json");
        fs::write(&path, MANIFEST)?;
        let mut app = project(current.path())?;
        let (recent, _) = Document::load(&path)?;
        app.recent_projects.record(&recent, "Project");
        let ctx = egui::Context::default();
        app.select_recent_project(&ctx, path.clone());
        assert!(app.document_open.is_none());
        let dialog = app.document_dialog.take().unwrap();
        app.apply_document_dialog(&ctx, &dialog, Unsaved::Discard)?;
        app.document_dialog = Some(dialog);
        finish_open(&mut app, &ctx)?;

        assert_eq!(app.editor.document.as_ref().unwrap().path(), path);
        assert!(!app.editor.session.is_dirty());
        assert!(app.document_dialog.is_none());
        assert_eq!(fs::read(current.path().join("project.json"))?, MANIFEST);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn background_save_and_open_reloads_a_shared_manifest_in_the_new_root() -> Result<()> {
        let current = tempfile::tempdir()?;
        let destination = tempfile::tempdir()?;
        let path = destination.path().join("project.json");
        let mut app = project(current.path())?;
        std::os::unix::fs::symlink(current.path().join("project.json"), &path)?;
        let ctx = egui::Context::default();
        app.start_document_open(&ctx, &path, false, Unsaved::Save)?;
        finish_open(&mut app, &ctx)?;

        assert_eq!(app.editor.document.as_ref().unwrap().path(), path);
        assert_eq!(app.editor.session.project().title, "Edited");
        assert!(!app.editor.session.is_dirty());
        assert_eq!(app.recent_projects.projects().len(), 2);
        Ok(())
    }

    #[test]
    fn close_project_cancel_keeps_dirty_project_open() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut app = project(directory.path())?;
        app.start_close_project();
        assert!(app.document_dialog.is_some());
        let context = egui::Context::default();
        let _ = context.run_ui(egui::RawInput::default(), |ui| {
            app.show_document_dialog(ui.ctx());
        });
        let _ = context.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                app.show_document_dialog(ui.ctx());
            },
        );
        assert!(app.document_dialog.is_none());
        assert!(!app.return_to_projects);
        assert!(app.editor.session.is_dirty());
        assert_eq!(fs::read(directory.path().join("project.json"))?, MANIFEST);
        Ok(())
    }

    #[test]
    fn close_project_save_and_discard_have_distinct_disk_outcomes() -> Result<()> {
        for policy in [Unsaved::Save, Unsaved::Discard] {
            let directory = tempfile::tempdir()?;
            let root = directory.path();
            let mut app = project(root)?;
            assert!(app.close_project(Unsaved::Reject).is_err());
            assert!(!app.return_to_projects);
            app.close_project(policy)?;
            assert!(app.return_to_projects);
            let (_, reloaded) = Document::load(root)?;
            let title = &reloaded.project().title;
            assert_eq!(
                title,
                if policy == Unsaved::Save {
                    "Edited"
                } else {
                    "Project"
                }
            );
        }
        Ok(())
    }

    #[test]
    fn close_project_conflicted_save_keeps_edits_and_disk_unchanged() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let mut app = project(root)?;
        let mut changed = MANIFEST.to_vec();
        changed.push(b'\n');
        fs::write(root.join("project.json"), &changed)?;
        assert!(app.close_project(Unsaved::Save).is_err());
        assert!(!app.return_to_projects);
        assert!(app.editor.session.is_dirty());
        assert_eq!(app.editor.session.project().title, "Edited");
        assert_eq!(fs::read(root.join("project.json"))?, changed);
        Ok(())
    }

    #[test]
    fn new_project_validates_before_asking_and_creates_only_after_confirmation() -> Result<()> {
        let current = tempfile::tempdir()?;
        let destination = tempfile::tempdir()?;
        let folder = destination.path().join("Games/Team/New Game");
        let mut app = project(current.path())?;
        let state = current.path().join("editor-state");
        app.recent_projects = RecentProjects::load(Some(state.clone()));
        app.start_document_dialog(Operation::New);
        let mut dialog = app.document_dialog.take().unwrap();
        dialog.new_project = NewProject::test_draft("", &folder);
        assert!(dialog.request_new(true).is_err());
        assert!(!dialog.confirm_new);
        dialog.new_project = NewProject::test_draft("New Game", &folder);
        assert!(dialog.request_new(true)?.is_none() && dialog.confirm_new);
        assert!(!destination.path().join("Games").exists());
        assert!(app.editor.session.is_dirty());
        let context = egui::Context::default();
        assert!(
            app.apply_document_dialog(&context, &dialog, Unsaved::Reject)
                .is_err()
        );
        assert_eq!(app.recent_projects.new_project_parent(), None);
        app.apply_document_dialog(&context, &dialog, Unsaved::Discard)?;
        assert_eq!(app.editor.session.project().title, "New Game");
        assert!(!app.editor.session.is_dirty());
        assert!(folder.join(zeph_render::PROJECT_MANIFEST).is_file());
        assert_eq!(fs::read(current.path().join("project.json"))?, MANIFEST);
        assert_eq!(
            RecentProjects::load(Some(state))
                .new_project_parent()
                .as_deref(),
            folder.parent()
        );
        Ok(())
    }

    #[test]
    fn dropping_a_project_descriptor_uses_the_unsaved_switch_dialog() -> Result<()> {
        let current = tempfile::tempdir()?;
        let destination = tempfile::tempdir()?;
        let target = destination.path().join("Target Game.zephproject");
        fs::write(&target, MANIFEST)?;
        let mut app = project(current.path())?;
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(
            egui::RawInput {
                dropped_files: vec![egui::DroppedFile {
                    path: Some(target.clone()),
                    ..Default::default()
                }],
                ..Default::default()
            },
            |ui| app.open_dropped_project(ui.ctx()),
        );
        assert!(app.document_open.is_none());
        assert_eq!(app.editor.session.project().title, "Edited");
        assert!(app.editor.session.is_dirty());
        let dialog = app.document_dialog.take().unwrap();
        assert_eq!(dialog.selected.as_ref().unwrap().path, target);
        assert!(
            app.apply_document_dialog(&ctx, &dialog, Unsaved::Reject)
                .is_err()
        );
        app.apply_document_dialog(&ctx, &dialog, Unsaved::Discard)?;
        finish_open(&mut app, &ctx)?;
        assert_eq!(app.editor.document.as_ref().unwrap().path(), target);
        assert_eq!(fs::read(current.path().join("project.json"))?, MANIFEST);
        Ok(())
    }
}
