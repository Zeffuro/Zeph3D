use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
    thread,
};

use anyhow::{Context, Result};
use eframe::egui;

use super::{
    Document, Panel,
    git::{self, ChangedFile, CommitDetails, Patch, PatchKind, Review, Snapshot},
};

mod diff;
mod files;
mod history;

use files::ChangeGroup;

const STAGE_ALL: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    egui::Modifiers::COMMAND.plus(egui::Modifiers::ALT),
    egui::Key::A,
);

#[derive(Default)]
pub(super) struct SourceControl {
    project: Option<Project>,
    pub open_panel: Option<Panel>,
}

struct Project {
    root: PathBuf,
    changes_filter: String,
    commit_filter: String,
    history_path_filter: String,
    summary: String,
    description: String,
    notice: Option<String>,
    snapshot: Option<Snapshot>,
    commit: Option<(String, CommitDetails)>,
    file: Option<(DiffContext, ChangedFile)>,
    patches: Vec<Patch>,
    worker: Option<Worker>,
    error: Option<String>,
}

enum Request {
    Refresh,
    CommitDetails(String),
    Diff(DiffContext, ChangedFile),
    Stage(ChangedFile, bool),
    StageAll(Vec<ChangedFile>),
    UnstageAll(Vec<ChangedFile>),
    CreateCommit(Review, String),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum DiffContext {
    Changes(ChangeGroup),
    History(String),
}

impl DiffContext {
    fn commit(&self) -> Option<&str> {
        match self {
            Self::Changes(_) => None,
            Self::History(id) => Some(id),
        }
    }

    fn includes(&self, patch: PatchKind) -> bool {
        match self {
            Self::Changes(ChangeGroup::Staged) => patch == PatchKind::Staged,
            Self::Changes(ChangeGroup::Unstaged) => {
                matches!(patch, PatchKind::Unstaged | PatchKind::Untracked)
            }
            Self::Changes(ChangeGroup::Conflicts) | Self::History(_) => true,
        }
    }
}

enum Response {
    Refresh(Option<Snapshot>),
    CommitDetails(String, CommitDetails),
    Diff(Vec<Patch>),
    Mutated(Option<String>, Result<Option<Snapshot>>),
}

struct Worker {
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<Response>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl SourceControl {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        document: Option<&Document>,
        panel: Panel,
        dirty: bool,
    ) {
        let Some(document) = document else {
            self.project = None;
            ui.label("Open a project to use Git.");
            return;
        };
        let root = document.project_root_identity();
        if self
            .project
            .as_ref()
            .is_none_or(|project| project.root != root)
        {
            let mut project = Project {
                root: root.to_owned(),
                changes_filter: String::new(),
                commit_filter: String::new(),
                history_path_filter: String::new(),
                summary: String::new(),
                description: String::new(),
                notice: None,
                snapshot: None,
                commit: None,
                file: None,
                patches: Vec::new(),
                worker: None,
                error: None,
            };
            project.start(ui.ctx(), Request::Refresh);
            self.project = Some(project);
        }
        let open = ui
            .push_id((root, panel), |ui| {
                self.project.as_mut().expect("active project").show(
                    ui,
                    document.root(),
                    panel,
                    dirty,
                )
            })
            .inner;
        if open.is_some() {
            self.open_panel = open;
        }
    }
}

impl Project {
    fn start(&mut self, ctx: &egui::Context, request: Request) {
        self.error = None;
        let root = self.root.clone();
        let repaint = ctx.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, result) = mpsc::channel();
        let launch = thread::Builder::new()
            .name("zeph-git".into())
            .spawn(move || {
                let outcome = match request {
                    Request::Refresh => git::snapshot(&root, &worker_cancel).map(Response::Refresh),
                    Request::CommitDetails(id) => git::commit_details(&root, &id, &worker_cancel)
                        .map(|details| Response::CommitDetails(id, details)),
                    Request::Diff(context, file) => {
                        git::diff(&root, context.commit(), &file, &worker_cancel).map(|patches| {
                            Response::Diff(
                                patches
                                    .into_iter()
                                    .filter(|patch| context.includes(patch.kind))
                                    .collect(),
                            )
                        })
                    }
                    Request::Stage(file, stage) => {
                        git::change_stage(&root, &file, stage, &worker_cancel)
                            .map(|()| Response::Mutated(None, git::snapshot(&root, &worker_cancel)))
                    }
                    Request::StageAll(files) => git::stage_all(&root, &files, &worker_cancel)
                        .map(|()| Response::Mutated(None, git::snapshot(&root, &worker_cancel))),
                    Request::UnstageAll(files) => git::unstage_all(&root, &files, &worker_cancel)
                        .map(|()| Response::Mutated(None, git::snapshot(&root, &worker_cancel))),
                    Request::CreateCommit(review, message) => {
                        git::create_commit(&root, &review, &message, &worker_cancel).map(|id| {
                            Response::Mutated(Some(id), git::snapshot(&root, &worker_cancel))
                        })
                    }
                };
                if sender.send(outcome).is_ok() {
                    repaint.request_repaint();
                }
            });
        match launch.context("Start Git in the background") {
            Ok(_) => self.worker = Some(Worker { cancel, result }),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn poll(&mut self) {
        let Some(worker) = &self.worker else { return };
        match worker.result.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.error = Some("Git worker closed unexpectedly".into())
            }
            Ok(Err(error)) => self.error = Some(format!("{error:#}")),
            Ok(Ok(Response::Refresh(snapshot))) => self.snapshot = snapshot,
            Ok(Ok(Response::CommitDetails(id, details))) => self.commit = Some((id, details)),
            Ok(Ok(Response::Diff(patches))) => self.patches = patches,
            Ok(Ok(Response::Mutated(id, refreshed))) => {
                if let Some(id) = id {
                    self.summary.clear();
                    self.description.clear();
                    self.notice = Some(format!("Committed {}", &id[..12]));
                }
                self.snapshot = None;
                if self
                    .file
                    .as_ref()
                    .is_some_and(|(context, _)| context.commit().is_none())
                {
                    self.clear_file();
                }
                match refreshed {
                    Ok(snapshot) => self.snapshot = snapshot,
                    Err(error) => self.error = Some(format!("Refresh Git status: {error:#}")),
                }
            }
        }
        self.worker = None;
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        display_root: &Path,
        panel: Panel,
        dirty: bool,
    ) -> Option<Panel> {
        self.poll();
        let busy = self.worker.is_some();
        if panel == Panel::GitDiff {
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if let Some((context, file)) = &self.file {
                if matches!(
                    context,
                    DiffContext::Changes(ChangeGroup::Unstaged | ChangeGroup::Conflicts)
                ) && self
                    .snapshot
                    .as_ref()
                    .is_some_and(|state| state.filters_disabled)
                {
                    ui.weak("Preview uses working files with custom Git filters disabled.");
                }
                diff::show(ui, context, file, &self.patches, busy);
            } else {
                ui.weak("Select a file in Commit or Git History.");
            }
            return None;
        }
        let other = if panel == Panel::SourceControl {
            Panel::GitHistory
        } else {
            Panel::SourceControl
        };
        let mut navigate = false;
        let refresh = ui
            .horizontal_wrapped(|ui| {
                let refresh = ui
                    .add_enabled(!busy, egui::Button::new("Refresh"))
                    .clicked();
                navigate = ui.button(other.label()).clicked();
                if busy {
                    ui.spinner();
                }
                if let Some(snapshot) = &self.snapshot {
                    if let Some(branch) = &snapshot.branch {
                        ui.strong(branch);
                        if snapshot.head.is_none() {
                            ui.weak("No commits yet");
                        }
                    } else {
                        let head = snapshot.head.as_deref().unwrap_or_default();
                        ui.strong(format!("Detached HEAD ({})", &head[..head.len().min(12)]));
                    }
                }
                refresh
            })
            .inner;
        ui.add(egui::Label::new(display_root.display().to_string()).truncate())
            .on_hover_text(display_root.display().to_string());
        if refresh {
            self.snapshot = None;
            self.commit = None;
            self.clear_file();
            self.start(ui.ctx(), Request::Refresh);
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if navigate {
            return Some(other);
        }
        if self.snapshot.is_none() {
            if self.worker.is_none() && self.error.is_none() {
                ui.weak("Initialize Git in this project folder, then refresh.");
            }
            return None;
        }

        ui.separator();
        let action = match panel {
            Panel::SourceControl => {
                ui.add_enabled_ui(!busy, |ui| self.show_changes(ui, dirty))
                    .inner
            }
            Panel::GitHistory => ui.add_enabled_ui(!busy, |ui| self.show_history(ui)).inner,
            _ => unreachable!("Git panel"),
        };
        if let Some(request) = action {
            return self.dispatch(ui.ctx(), request);
        }
        None
    }

    fn show_changes(&mut self, ui: &mut egui::Ui, dirty: bool) -> Option<Request> {
        let snapshot = self.snapshot.as_ref().expect("a snapshot was loaded");
        let staged = snapshot.files.iter().filter(|file| file.staged()).count();
        let unstaged = snapshot.files.iter().filter(|file| file.unstaged()).count();
        ui.add(
            egui::TextEdit::singleline(&mut self.summary)
                .hint_text("Summary")
                .desired_width(f32::INFINITY),
        );
        ui.add(
            egui::TextEdit::multiline(&mut self.description)
                .hint_text("Description (optional)")
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        if dirty {
            ui.weak("Git sees the files currently saved on disk.");
        }
        if snapshot.operation {
            ui.weak("Finish the current Git operation in your Git client.");
        } else if snapshot.branch.is_none() {
            ui.weak("Check out a local branch to commit.");
        } else if staged > 0 && snapshot.review.is_none() {
            ui.weak("Resolve conflicts or refresh Git status to review staged files.");
        }
        let ready = !snapshot.operation && !self.summary.trim().is_empty();
        let commit = ui
            .add_enabled(
                ready && snapshot.review.is_some(),
                egui::Button::new("Commit"),
            )
            .on_hover_text("Commit all staged files, including files staged outside the editor")
            .clicked();
        if commit && let Some(review) = &snapshot.review {
            let summary = self.summary.trim();
            let description = self.description.trim();
            let message = if description.is_empty() {
                summary.to_owned()
            } else {
                format!("{summary}\n\n{description}")
            };
            return Some(Request::CreateCommit(review.clone(), message));
        }
        if let Some(notice) = &self.notice {
            ui.label(notice);
        }
        ui.separator();
        let can_change_stage =
            !snapshot.operation && !snapshot.files.iter().any(ChangedFile::conflicted);
        let stage_all = can_change_stage && unstaged > 0;
        let shortcut = ui.ctx().format_shortcut(&STAGE_ALL);
        let (stage_clicked, unstage_clicked) = ui
            .horizontal_wrapped(|ui| {
                let stage = ui
                    .add_enabled(stage_all, egui::Button::new("Stage All"))
                    .on_hover_text(format!(
                        "Stage all unstaged files listed at the last refresh ({shortcut})"
                    ))
                    .clicked();
                let unstage = ui
                    .add_enabled(
                        can_change_stage && staged > 0,
                        egui::Button::new("Unstage All"),
                    )
                    .on_hover_text(
                        "Unstage files listed at the last refresh while keeping your working files",
                    )
                    .clicked();
                (stage, unstage)
            })
            .inner;
        if unstage_clicked {
            return Some(Request::UnstageAll(snapshot.files.clone()));
        }
        if stage_clicked
            || (stage_all
                && ui.is_enabled()
                && ui.input_mut(|input| input.consume_shortcut(&STAGE_ALL)))
        {
            return Some(Request::StageAll(snapshot.files.clone()));
        }
        files::list(
            ui,
            &mut self.changes_filter,
            &snapshot.files,
            self.file.as_ref(),
            None,
            !snapshot.operation,
        )
    }

    fn show_history(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        let snapshot = self.snapshot.as_ref().expect("a snapshot was loaded");
        let current = self.commit.as_ref().map(|(id, _)| id.as_str());
        if let Some(id) = history::list(ui, &snapshot.history, current, &mut self.commit_filter) {
            return Some(Request::CommitDetails(id));
        }
        let (id, details) = self.commit.as_ref()?;
        let commit = snapshot.history.iter().find(|commit| commit.id == *id)?;
        history::details(ui, commit, details);
        files::list(
            ui,
            &mut self.history_path_filter,
            &details.files,
            self.file.as_ref(),
            Some(id),
            false,
        )
    }

    fn dispatch(&mut self, ctx: &egui::Context, request: Request) -> Option<Panel> {
        let panel = match &request {
            Request::CommitDetails(id) => {
                self.commit = None;
                self.history_path_filter.clear();
                if self.file.as_ref().is_some_and(|(context, _)| {
                    context.commit().is_some_and(|selected| selected != id)
                }) {
                    self.clear_file();
                }
                None
            }
            Request::Diff(context, file) => {
                self.file = Some((context.clone(), file.clone()));
                self.patches.clear();
                Some(Panel::GitDiff)
            }
            _ => None,
        };
        self.start(ctx, request);
        panel
    }

    fn clear_file(&mut self) {
        self.file = None;
        self.patches.clear();
    }
}
