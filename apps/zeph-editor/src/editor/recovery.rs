use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::Editor;

mod chooser;
mod compare;
mod store;
#[cfg(test)]
mod tests;
mod timed;
use compare::Comparison;
use store::{
    AvailableCopy, MAX_FILES, MAX_SNAPSHOT, MAX_STORAGE, OwnedCopy, RetainedCopy, Snapshot, Store,
    legacy,
};
use timed::PendingSnapshot;

const SAVE_DELAY: Duration = Duration::from_secs(12);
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
    pending: Option<PendingSnapshot>,
    visible: bool,
    compare: Option<Comparison>,
    error: Option<String>,
    timed_error: Option<String>,
}

enum Choice {
    Select(PathBuf),
    Restore,
    Compare,
    Discard(blake3::Hash),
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
        self.recovery.compare = None;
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
                if let Some(comparison) = &mut self.recovery.compare
                    && comparison.path == copy.path()
                {
                    comparison.copy_changed = true;
                }
                self.recovery.pending = None;
                self.recovery.timed_error = None;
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
        self.discard_session_recovery_matching(None)
    }

    fn discard_session_recovery_matching(&mut self, expected: Option<blake3::Hash>) -> Result<()> {
        self.recovery.pending = None;
        if let Some((store, copy)) = self
            .recovery
            .store
            .as_ref()
            .zip(self.recovery.owned.as_ref())
        {
            // A chooser discard can retire the original only while it duplicates the selection.
            if let Some((original, fingerprint)) = self.recovery.restored_from.as_ref()
                && expected.is_none_or(|selected| selected == *fingerprint)
            {
                if let Some(expected) = expected {
                    ensure!(
                        store.fingerprint(copy.path())? == expected,
                        "The recovery copy changed. Reopen Recovery Copies to review it."
                    );
                }
                store.remove_if_unchanged(original, *fingerprint)?;
                if self.recovery.choice.as_deref() == Some(original.as_path()) {
                    self.recovery.choice = None;
                }
            }
            store.remove_owned(copy, expected)?;
            self.recovery.restored_from = None;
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
        self.clear_timed_recovery_error();
        Ok(())
    }

    pub(super) fn cancel_timed_recovery(&mut self) {
        self.recovery.pending = None;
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
        let now = Instant::now();
        let current_revision = self.session.revision();
        let (revision, prepared) = if let Some(pending) = &self.recovery.pending {
            let Some(result) = pending.poll() else {
                return;
            };
            self.recovery.pending = None;
            result
        } else {
            if self.recovery.revision == Some(current_revision) {
                return;
            }
            let due = *self.recovery.due.get_or_insert(now + SAVE_DELAY);
            if now < due {
                ctx.request_repaint_after(due - now);
                return;
            }
            self.recovery.due = Some(now + SAVE_DELAY);
            let start = Snapshot::capture(document, &self.session)
                .and_then(|snapshot| PendingSnapshot::start(current_revision, snapshot, ctx));
            match start {
                Ok(pending) => {
                    self.recovery.pending = Some(pending);
                    ctx.request_repaint_after(SAVE_DELAY);
                    return;
                }
                Err(error) => (current_revision, Err(error)),
            }
        };
        let snapshot =
            prepared.and_then(|snapshot| store.publish(snapshot, self.recovery.owned.as_ref()));
        match snapshot {
            Ok(copy) => {
                if self.recovery.choice.is_some()
                    && self.recovery.choice.as_deref()
                        == self.recovery.current_copy().map(OwnedCopy::path)
                {
                    self.recovery.choice = Some(copy.path().to_owned());
                    if let Some(comparison) = &mut self.recovery.compare {
                        comparison.copy_changed = true;
                    }
                }
                self.recovery.owned = Some(copy);
                self.recovery.restored_manual = None;
                self.recovery.revision = Some(revision);
                if current_revision != revision
                    && let Some(due) = self.recovery.due
                {
                    ctx.request_repaint_after(due.saturating_duration_since(now));
                }
                if self.clear_timed_recovery_error() {
                    ctx.request_repaint();
                }
            }
            Err(error) => {
                let message = format!("{WRITE_ERROR_PREFIX}{error:#}");
                if self.error.is_none() || self.error == self.recovery.timed_error {
                    self.error = Some(message.clone());
                } else {
                    self.profiler
                        .note_command_error(&message, Some(&self.selected));
                }
                self.recovery.error = Some(message.clone());
                self.recovery.timed_error = Some(message);
                ctx.request_repaint_after(SAVE_DELAY);
            }
        }
    }

    fn clear_timed_recovery_error(&mut self) -> bool {
        let Some(previous) = self.recovery.timed_error.take() else {
            return false;
        };
        if self.recovery.error.as_ref() == Some(&previous) {
            self.recovery.error = None;
        }
        if self.error.as_ref() == Some(&previous) {
            self.error = None;
        }
        true
    }

    pub(super) fn show_recovery(&mut self, ctx: &egui::Context) -> bool {
        if !self.recovery.visible {
            return false;
        }
        if self
            .recovery
            .compare
            .as_ref()
            .is_some_and(|comparison| !comparison.matches_session(&self.session))
        {
            self.recovery.compare = None;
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
        let snapshot = self
            .recovery
            .choice
            .as_deref()
            .filter(|_| self.recovery.compare.is_none())
            .map(|path| {
                if is_legacy {
                    legacy::read(document, path)
                } else {
                    store.read_for_restore(path)
                }
            });
        let can_restore = !self.session.is_dirty() && self.scene_navigation_enabled();
        let screen = ctx.content_rect().size();
        let modal = egui::Modal::new(egui::Id::new("recover-project")).show(ctx, |ui| {
            ui.set_min_width(340.0);
            if self.recovery.compare.is_some() {
                ui.set_width((screen.x - 32.0).clamp(340.0, 900.0));
            }
            if let Some(comparison) = &mut self.recovery.compare {
                ui.horizontal_wrapped(|ui| {
                    ui.heading("Project recovery");
                    comparison.navigation(ui);
                });
            } else {
                ui.heading("Project recovery");
            }
            if let Ok((files, bytes)) = usage {
                ui.weak(chooser::usage_label(files, bytes))
                    .on_hover_text(format!(
                        "Recovery files use {bytes} B. This editor retains up to {MAX_FILES} copies and {} MiB across projects. Up to {} MiB extra is reserved during a write. Legacy drafts in project folders are excluded.",
                        MAX_STORAGE / (1024 * 1024),
                        MAX_SNAPSHOT / (1024 * 1024),
                    ));
            }
            if let Some(error) = &self.recovery.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if let Some(path) = self.recovery.select_copy(ui, &legacy_path) {
                return Some(Choice::Select(path));
            }
            let snapshot = match self.recovery.compare.as_ref() {
                Some(comparison) => Some(Ok((&comparison.snapshot, comparison.fingerprint))),
                None => snapshot.as_ref().map(|result| result.as_ref().map(|(draft, hash)| (draft, *hash))),
            };
            let (snapshot, fingerprint) = match snapshot {
                Some(Ok(copy)) => copy,
                Some(Err(error)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
                    return self.recovery.damaged_actions(ui, is_legacy);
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
            let copy_changed = self.recovery.compared_copy_changed();
            if copy_changed {
                ui.label("The recovery copy changed. Close the comparison to review the available copy.");
            }
            if let Some(comparison) = &mut self.recovery.compare {
                comparison.show(ui, (screen.y - 270.0).clamp(96.0, 280.0));
            }
            self.recovery.actions(ui, matches && can_restore, is_legacy, fingerprint)
        });
        if let Some(choice) = modal.inner {
            match self.apply_recovery_choice(choice) {
                Ok(()) => {}
                Err(error) => self.recovery.error = Some(format!("{error:#}")),
            }
        } else if modal.should_close() {
            self.recovery.visible = false;
            self.recovery.compare = None;
        }
        true
    }

    fn apply_recovery_choice(&mut self, choice: Choice) -> Result<()> {
        if let Choice::Select(path) = choice {
            self.recovery.choice = Some(path);
            self.recovery.error = None;
            self.recovery.compare = None;
            return Ok(());
        }
        if matches!(choice, Choice::Compare) && self.recovery.compare.take().is_some() {
            return Ok(());
        }
        let Some((path, document)) = self.recovery.choice.as_ref().zip(self.document.as_ref())
        else {
            self.recovery.visible = false;
            self.recovery.compare = None;
            return Ok(());
        };
        let is_legacy = *path == legacy::draft_path(document);
        let store = self.recovery.store.as_ref();
        match choice {
            Choice::Select(_) => unreachable!(),
            Choice::Keep => {}
            Choice::Compare => {
                let (snapshot, fingerprint) = if is_legacy {
                    legacy::read(document, path)?
                } else {
                    store
                        .context("No editor state directory is configured")?
                        .read_for_restore(path)?
                };
                if self
                    .recovery
                    .current_copy()
                    .is_none_or(|copy| copy.path() != path)
                {
                    ensure!(
                        fingerprint == self.recovery.fingerprint(path)?,
                        "The recovery copy changed. Reopen Recovery Copies to review it."
                    );
                }
                self.recovery.compare = Some(Comparison::new(
                    snapshot,
                    path.clone(),
                    fingerprint,
                    &self.session,
                ));
                return Ok(());
            }
            Choice::Discard(selected) => {
                ensure!(
                    !is_legacy,
                    "Legacy recovery drafts are preserved in the project folder"
                );
                self.recovery.check_compared_copy(selected)?;
                if self.recovery.owned.as_ref().map(OwnedCopy::path) == Some(path.as_path()) {
                    self.discard_session_recovery_matching(Some(selected))?;
                    self.recovery.revision = Some(self.session.revision());
                } else if let Some(copy) = self
                    .recovery
                    .restored_manual
                    .as_ref()
                    .filter(|copy| copy.path() == path)
                {
                    store
                        .context("No editor state directory is configured")?
                        .remove_owned(copy, Some(selected))?;
                    self.recovery.restored_manual = None;
                } else {
                    ensure!(
                        selected == self.recovery.fingerprint(path)?
                            && store
                                .context("No editor state directory is configured")?
                                .remove_if_unchanged(path, selected)?,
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
                self.recovery.check_compared_copy(fingerprint)?;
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
                        document
                            .check_source()
                            .context("The base project has changed on disk")?;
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
                self.recovery.pending = None;
                self.clear_timed_recovery_error();
                self.recovery.revision = Some(self.session.revision());
                self.reconcile_scene_tabs();
                let id = self.selected.clone();
                self.activate_scene_tab(id)?;
                self.status = "Recovered unsaved changes".into();
            }
        }
        self.recovery.error = None;
        self.recovery.visible = false;
        self.recovery.compare = None;
        Ok(())
    }
}

impl Recovery {
    fn compared_copy_changed(&self) -> bool {
        self.compare.as_ref().is_some_and(|comparison| {
            comparison.copy_changed || self.choice.as_deref() != Some(comparison.path.as_path())
        })
    }

    fn check_compared_copy(&self, fingerprint: blake3::Hash) -> Result<()> {
        ensure!(
            !self.compared_copy_changed()
                && self
                    .compare
                    .as_ref()
                    .is_none_or(|comparison| comparison.fingerprint == fingerprint),
            "The recovery copy changed. Reopen Recovery Copies to review it."
        );
        Ok(())
    }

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
