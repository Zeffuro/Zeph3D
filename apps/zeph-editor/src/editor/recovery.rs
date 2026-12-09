use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::Editor;

mod store;
#[cfg(test)]
mod tests;
use store::{
    AvailableCopy, MAX_FILES, MAX_SNAPSHOT, MAX_STORAGE, OwnedCopy, RetainedCopy, Snapshot, Store,
    legacy,
};

const SAVE_DELAY: Duration = Duration::from_secs(12);
const MAX_COMPARE_BYTES: usize = 64 * 1024;
const WRITE_ERROR_PREFIX: &str = "Write recovery copy: ";
pub(super) const SHOW_RECOVERY: &str = "show_recovery";
pub(super) const NO_MANUAL_DRAFT: &str =
    "No manual recovery draft is available. Open Recovery Copies to review timed copies.";

#[derive(Default)]
pub(super) struct Recovery {
    store: Option<Store>,
    owned: Option<OwnedCopy>,
    manual: Option<RetainedCopy>,
    // The store must retain this checkpoint while it backs the recovered session.
    restored_manual: Option<OwnedCopy>,
    restored_from: Option<(PathBuf, blake3::Hash)>,
    available: Vec<AvailableCopy>,
    choice: Option<PathBuf>,
    revision: Option<u64>,
    due: Option<Instant>,
    visible: bool,
    compare: bool,
    error: Option<String>,
}

enum Choice {
    Select(PathBuf),
    Restore,
    Compare,
    Discard,
    Keep,
}

impl Editor {
    pub(super) fn load_recovery(&mut self, state_directory: Option<&Path>) {
        self.recovery = Recovery::default();
        let fallback = state_directory
            .is_none()
            .then(super::default_state_directory)
            .flatten();
        if let Some((directory, document)) = state_directory
            .or(fallback.as_deref())
            .zip(self.document.as_ref())
        {
            self.recovery.store = Some(Store::new(directory, document));
        }
        if state_directory.is_some() && self.recovery.store.is_some() {
            self.open_recovery();
            self.recovery.visible = self.recovery.choice.is_some();
        }
    }

    pub(super) fn open_recovery(&mut self) {
        self.refresh_recovery_copies();
        self.recovery.visible = self.recovery.store.is_some();
    }

    fn refresh_recovery_copies(&mut self) {
        let Some(document) = self.document.as_ref() else {
            return;
        };
        if self
            .recovery
            .error
            .as_deref()
            .is_some_and(|error| !error.starts_with(WRITE_ERROR_PREFIX))
        {
            self.recovery.error = None;
        }
        self.recovery.available = match self.recovery.store.as_ref().map(Store::available) {
            Some(Ok(available)) => {
                if let Some(error) = available.error {
                    self.recovery.error = Some(format!("{error:#}"));
                }
                available.entries
            }
            Some(Err(error)) => {
                self.recovery.error = Some(format!("Read recovery store: {error:#}"));
                Vec::new()
            }
            None => Vec::new(),
        };
        self.recovery.available.extend(legacy::available(document));
        self.recovery.choice = self
            .recovery
            .current_copy()
            .map(|copy| copy.path().to_owned())
            .or_else(|| {
                self.recovery
                    .available
                    .first()
                    .map(|entry| entry.path.clone())
            });
        self.recovery.compare = false;
    }

    pub(super) fn recovery_available(&self) -> bool {
        self.recovery.store.is_some()
    }

    pub(super) fn manual_recovery_available(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|document| legacy::draft_path(document).is_file())
            || self
                .recovery
                .store
                .as_ref()
                .is_some_and(|store| store.has_manual_copy().unwrap_or(true))
    }

    pub(super) fn write_recovery_draft(&mut self) -> Result<()> {
        let result = (|| {
            let document = self.document.as_ref().context("No document is open")?;
            let store = self
                .recovery
                .store
                .as_ref()
                .context("No editor state directory is configured")?;
            document
                .check_source()
                .context("Project changed on disk. Use Save As to keep the current edits.")?;
            let snapshot = Snapshot::from_session(document, &self.session)?;
            store.write_retained(&snapshot, self.recovery.manual.as_ref())
        })()
        .context("Write recovery copy");
        match result {
            Ok(copy) => {
                self.recovery.manual = Some(copy);
                self.recovery.restored_manual = None;
                self.recovery.revision = Some(self.session.revision());
                self.recovery.due = None;
                self.recovery.error = None;
                self.status = "Recovery draft written".into();
                self.error = None;
                Ok(())
            }
            Err(error) => {
                self.recovery.error = Some(format!("{error:#}"));
                Err(error)
            }
        }
    }

    pub(super) fn restore_recovery_draft(&mut self) -> Result<()> {
        self.refresh_recovery_copies();
        let legacy_path = self.document.as_ref().map(legacy::draft_path);
        self.recovery.choice = self
            .recovery
            .available
            .iter()
            .find(|copy| copy.manual)
            .or_else(|| {
                self.recovery
                    .available
                    .iter()
                    .find(|copy| Some(copy.path.as_path()) == legacy_path.as_deref())
            })
            .map(|copy| copy.path.clone());
        if self.recovery.choice.is_none() {
            if let Some(error) = &self.recovery.error {
                anyhow::bail!("{error}");
            }
            if self
                .recovery
                .store
                .as_ref()
                .map(Store::has_manual_copy)
                .transpose()?
                .unwrap_or(false)
            {
                anyhow::bail!(
                    "A manual recovery draft is in use or changed. Reopen Recovery Copies to review it."
                );
            }
            anyhow::bail!("{NO_MANUAL_DRAFT}");
        }
        self.apply_recovery_choice(Choice::Restore)?;
        self.status = "Recovery draft restored".into();
        Ok(())
    }

    pub(super) fn discard_session_recovery(&mut self) -> Result<()> {
        if let Some((store, copy)) = self
            .recovery
            .store
            .as_ref()
            .zip(self.recovery.owned.as_ref())
        {
            if let Some((original, fingerprint)) = self.recovery.restored_from.as_ref() {
                store.remove_if_unchanged(original, *fingerprint)?;
                if self.recovery.choice.as_deref() == Some(original.as_path()) {
                    self.recovery.choice = None;
                }
                self.recovery.restored_from = None;
            }
            store.remove_owned(copy)?;
            if self.recovery.choice.as_deref() == Some(copy.path()) {
                self.recovery.choice = None;
            }
            self.recovery.owned = None;
        }
        if let Some(copy) = self.recovery.restored_manual.take()
            && self.recovery.choice.as_deref() == Some(copy.path())
        {
            self.recovery.choice = None;
        }
        self.recovery.revision = None;
        self.recovery.due = None;
        Ok(())
    }

    pub(super) fn update_recovery(&mut self, ctx: &egui::Context) {
        if self.session.has_active_transaction() {
            return;
        }
        let Some((store, document)) = self.recovery.store.as_ref().zip(self.document.as_ref())
        else {
            return;
        };
        if !self.session.is_dirty() {
            if let Err(error) = self.discard_session_recovery() {
                self.recovery.error = Some(format!("Retire saved recovery copy: {error:#}"));
            }
            return;
        }
        let revision = self.session.revision();
        if self.recovery.revision == Some(revision) {
            return;
        }
        let now = Instant::now();
        let due = *self.recovery.due.get_or_insert(now + SAVE_DELAY);
        if now < due {
            ctx.request_repaint_after(due - now);
            return;
        }
        self.recovery.due = Some(now + SAVE_DELAY);
        let snapshot = Snapshot::from_session(document, &self.session)
            .and_then(|snapshot| store.write(&snapshot, self.recovery.owned.as_ref()));
        match snapshot {
            Ok(copy) => {
                if self.recovery.choice.is_some()
                    && self.recovery.choice.as_deref()
                        == self.recovery.current_copy().map(OwnedCopy::path)
                {
                    self.recovery.choice = Some(copy.path().to_owned());
                }
                self.recovery.owned = Some(copy);
                self.recovery.restored_manual = None;
                self.recovery.revision = Some(revision);
                self.recovery.error = None;
                if self
                    .error
                    .as_deref()
                    .is_some_and(|error| error.starts_with(WRITE_ERROR_PREFIX))
                {
                    self.error = None;
                    ctx.request_repaint();
                }
            }
            Err(error) => {
                self.recovery.error = Some(format!("{WRITE_ERROR_PREFIX}{error:#}"));
                self.error.clone_from(&self.recovery.error);
                ctx.request_repaint_after(SAVE_DELAY);
            }
        }
    }

    pub(super) fn show_recovery(&mut self, ctx: &egui::Context) -> bool {
        if !self.recovery.visible {
            return false;
        }
        let Some((store, document)) = self.recovery.store.as_ref().zip(self.document.as_ref())
        else {
            return false;
        };
        let usage = store.usage();
        let legacy_path = legacy::draft_path(document);
        let is_legacy = self.recovery.choice.as_deref() == Some(legacy_path.as_path());
        let is_manual = self
            .recovery
            .choice
            .as_deref()
            .is_some_and(|path| store.is_manual_copy(path));
        let snapshot = self.recovery.choice.as_deref().map(|path| {
            if is_legacy {
                legacy::read(document, path).map(|(snapshot, _)| snapshot)
            } else {
                store.read(path)
            }
        });
        let can_restore = !self.session.is_dirty() && self.scene_navigation_enabled();
        let modal = egui::Modal::new(egui::Id::new("recover-project")).show(ctx, |ui| {
            ui.set_min_width(340.0);
            ui.heading("Project recovery");
            if let Ok((files, bytes)) = usage {
                let mib = 1024.0 * 1024.0;
                ui.weak(format!("{files} recovery files, {:.1} MiB in use", bytes as f64 / mib))
                    .on_hover_text(format!(
                        "Retains up to {MAX_FILES} copies and {:.0} MiB, with up to {:.0} MiB reserved for one write.",
                        MAX_STORAGE as f64 / mib,
                        MAX_SNAPSHOT as f64 / mib
                    ));
            }
            if let Some(error) = &self.recovery.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if let Some(path) = self.recovery.select_copy(ui, &legacy_path) {
                return Some(Choice::Select(path));
            }
            let snapshot = match snapshot.as_ref() {
                Some(Ok(snapshot)) => snapshot,
                Some(Err(error)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
                    let can_discard = !is_legacy
                        && self
                            .recovery
                            .choice
                            .as_deref()
                            .is_some_and(|path| self.recovery.fingerprint(path).is_ok());
                    return ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(can_discard, egui::Button::new("Discard"))
                            .on_disabled_hover_text("This recovery copy could not be verified.")
                            .clicked()
                        {
                            return Some(Choice::Discard);
                        }
                        ui.button("Keep for later")
                            .clicked()
                            .then_some(Choice::Keep)
                    }).inner;
                }
                None => {
                    ui.label("No recovery copy is available for this project.");
                    return ui.button("Close").clicked().then_some(Choice::Keep);
                }
            };
            ui.label(format!(
                "{} {}",
                document
                    .path()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
                if is_legacy { "legacy recovery draft" } else if is_manual { "manual recovery draft" } else { "recovery copy" }
            ));
            ui.weak(format!(
                "Captured {}. Base modified {}.",
                timestamp_label(Some(snapshot.created)),
                timestamp_label(snapshot.base_modified)
            ));
            let matches = snapshot.matches_source(document);
            if !matches {
                ui.label("The source has changed since this copy was captured.");
            }
            if self.recovery.compare {
                self.recovery_comparison(ui, snapshot);
            }
            ui.horizontal_wrapped(|ui| {
                let restore = ui
                    .add_enabled(matches && can_restore, egui::Button::new("Restore"))
                    .on_hover_text(
                        "Load the recovered edits into the open project as unsaved changes.",
                    )
                    .on_disabled_hover_text(
                        "Restore requires a clean session and the same base files.",
                    );
                if restore.clicked() {
                    return Some(Choice::Restore);
                }
                if ui.button("Compare / Open draft").clicked() {
                    return Some(Choice::Compare);
                }
                if ui.add_enabled(!is_legacy, egui::Button::new("Discard"))
                    .on_disabled_hover_text("Legacy recovery drafts are preserved in the project folder.")
                    .clicked() {
                    return Some(Choice::Discard);
                }
                ui.button("Keep for later")
                    .clicked()
                    .then_some(Choice::Keep)
            })
            .inner
        });
        if let Some(choice) = modal.inner {
            match self.apply_recovery_choice(choice) {
                Ok(()) => {}
                Err(error) => self.recovery.error = Some(format!("{error:#}")),
            }
        } else if modal.should_close() {
            self.recovery.visible = false;
        }
        true
    }

    fn recovery_comparison(&self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        let current = self.session.manifest_json().and_then(|bytes| {
            let value: serde_json::Value = serde_json::from_slice(&bytes)?;
            Ok(serde_json::to_string_pretty(&value)?)
        });
        let recovered =
            serde_json::to_string_pretty(&snapshot.manifest).map_err(anyhow::Error::from);
        ui.columns(2, |columns| {
            recovery_preview(&mut columns[0], "Current project", current);
            recovery_preview(&mut columns[1], "Recovery copy", recovered);
        });
    }

    fn apply_recovery_choice(&mut self, choice: Choice) -> Result<()> {
        if let Choice::Select(path) = choice {
            self.recovery.choice = Some(path);
            self.recovery.error = None;
            return Ok(());
        }
        let Some((path, document)) = self.recovery.choice.as_ref().zip(self.document.as_ref())
        else {
            self.recovery.visible = false;
            return Ok(());
        };
        let is_legacy = *path == legacy::draft_path(document);
        let store = self.recovery.store.as_ref();
        match choice {
            Choice::Select(_) => unreachable!(),
            Choice::Keep => {}
            Choice::Compare => {
                self.recovery.compare = !self.recovery.compare;
                return Ok(());
            }
            Choice::Discard => {
                ensure!(
                    !is_legacy,
                    "Legacy recovery drafts are preserved in the project folder"
                );
                if self.recovery.owned.as_ref().map(OwnedCopy::path) == Some(path.as_path()) {
                    self.discard_session_recovery()?;
                    self.recovery.revision = Some(self.session.revision());
                } else if let Some(copy) = self
                    .recovery
                    .restored_manual
                    .as_ref()
                    .filter(|copy| copy.path() == path)
                {
                    store
                        .context("No editor state directory is configured")?
                        .remove_owned(copy)?;
                    self.recovery.restored_manual = None;
                } else {
                    let fingerprint = self.recovery.fingerprint(path)?;
                    ensure!(
                        store
                            .context("No editor state directory is configured")?
                            .remove_if_unchanged(path, fingerprint)?,
                        "The recovery copy changed or is in use. Reopen Recovery Copies to review it."
                    );
                }
                self.recovery.choice = None;
            }
            Choice::Restore => {
                self.ensure_scene_navigation()?;
                let (snapshot, fingerprint) = if is_legacy {
                    legacy::read(document, path)?
                } else {
                    store
                        .context("No editor state directory is configured")?
                        .read_for_restore(path)?
                };
                ensure!(
                    fingerprint == self.recovery.fingerprint(path)?,
                    "The recovery copy changed. Reopen Recovery Copies to review it."
                );
                ensure!(
                    snapshot.matches_source(document),
                    "The recovery base has changed. Open Recovery Copies to compare the draft."
                );
                document
                    .check_source()
                    .context("The base project has changed on disk")?;
                let source = serde_json::to_vec(&snapshot.manifest)?;
                let (owned, retained) = self.session.restore_manifest_with(
                    document.root(),
                    source.as_slice(),
                    || {
                        if is_legacy {
                            ensure!(
                                legacy::fingerprint(path)? == fingerprint,
                                "The legacy recovery draft changed before it could be restored"
                            );
                            return Ok((None, None));
                        }
                        let store = store.context("No editor state directory is configured")?;
                        if store.is_manual_copy(path) {
                            return store
                                .claim_retained_for_restore(path, fingerprint)
                                .map(|copy| (None, Some(copy)));
                        }
                        store
                            .claim_for_restore(&snapshot, path, fingerprint)
                            .map(|copy| (Some(copy), None))
                            .context("Reserve a recovery copy for this session")
                    },
                )?;
                if let Some(owned) = owned {
                    self.recovery.restored_from =
                        (path.as_path() != owned.path()).then(|| (path.clone(), fingerprint));
                    self.recovery.choice = Some(owned.path().to_owned());
                    self.recovery.owned = Some(owned);
                }
                self.recovery.restored_manual = retained;
                self.recovery.revision = Some(self.session.revision());
                self.reconcile_scene_tabs();
                let id = self.selected.clone();
                self.activate_scene_tab(id)?;
                self.status = "Recovered unsaved changes".into();
            }
        }
        self.recovery.error = None;
        self.recovery.visible = false;
        Ok(())
    }
}

impl Recovery {
    fn current_copy(&self) -> Option<&OwnedCopy> {
        self.owned.as_ref().or(self.restored_manual.as_ref())
    }

    fn fingerprint(&self, path: &Path) -> Result<blake3::Hash> {
        self.available
            .iter()
            .find(|copy| copy.path == path)
            .and_then(|copy| copy.fingerprint)
            .context("This draft could not be verified. Reopen Recovery Copies.")
    }

    fn select_copy(&self, ui: &mut egui::Ui, legacy_path: &Path) -> Option<PathBuf> {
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

fn timestamp_label(time: Option<SystemTime>) -> String {
    let Some(seconds) = time
        .and_then(|time| time.elapsed().ok())
        .map(|duration| duration.as_secs())
    else {
        return "at an unknown time".into();
    };
    match seconds {
        0..60 => "less than a minute ago".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} hr ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

fn recovery_preview(ui: &mut egui::Ui, heading: &str, body: Result<String>) {
    ui.strong(heading);
    match body {
        Ok(mut text) => {
            if text.len() > MAX_COMPARE_BYTES {
                text.truncate(text.floor_char_boundary(MAX_COMPARE_BYTES));
                ui.weak("Showing the first 64 KiB");
            }
            egui::ScrollArea::both()
                .id_salt(heading)
                .max_height(280.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .code_editor()
                            .interactive(false)
                            .desired_width(300.0),
                    );
                });
        }
        Err(error) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
        }
    }
}
