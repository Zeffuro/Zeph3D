use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_asset::AssetId;
use zeph_render::editing::EditSession;

use super::{
    AssetBrowser, Outcome, ReimportRequest, index,
    jobs::{Job, JobKind, JobProgress, JobResult},
    reimport::{self, ChangedPlan, ReimportReport, StagedReimport},
    source,
    watch::Changes,
};

#[derive(Default, Serialize)]
#[serde(tag = "state", content = "error", rename_all = "snake_case")]
pub(in crate::editor) enum PreviewRefresh {
    #[default]
    Idle,
    Pending,
    AfterPlay,
    AfterEdit,
    Loading,
    Updated,
    Failed(String),
}

impl PreviewRefresh {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }
}

#[derive(Default)]
pub(super) struct Notice {
    assets: Vec<AssetId>,
    pub status: PreviewRefresh,
    refresh_events: Option<Changes>,
}

impl AssetBrowser {
    pub(in crate::editor) fn take_reimport_notice(&mut self) -> Option<(PathBuf, Vec<AssetId>)> {
        let assets = std::mem::take(&mut self.reimport_notice.assets);
        (!assets.is_empty()).then(|| (self.root.join("assets"), assets))
    }

    pub(in crate::editor) fn set_preview_refresh(&mut self, state: PreviewRefresh) {
        self.reimport_notice.status = state;
    }

    pub(super) fn publish_reimport(
        &mut self,
        batch: StagedReimport,
        session: Option<&mut EditSession>,
    ) {
        if let Err(error) = session
            .context("Reimport publication needs an edit session")
            .and_then(|session| batch.validate_terrain(session))
        {
            self.failure(error);
            return;
        }
        if let Some(watcher) = &mut self.watcher {
            watcher.pause_cooked();
        }
        let result = batch.install();
        if result.is_ok() {
            self.mesh_preview.invalidate();
        }
        let refresh = self.refresh_reimport_index();
        self.record_reimport(result, refresh);
    }

    pub(super) fn refresh_reimport_index(&mut self) -> Result<()> {
        let pending = self.signal.as_ref().and_then(|signal| signal.take(false));
        let mut changes = Changes::rearm_assets();
        if let Some(pending) = pending.clone() {
            changes.combine(pending);
        }
        self.start_scan(changes, true)?;
        self.reimport_notice.refresh_events = pending;
        Ok(())
    }

    pub(super) fn finish_reimport_scan(&mut self, accepted: bool, watcher_failed: bool) {
        if let Some(events) = self.reimport_notice.refresh_events.take()
            && (!accepted || (watcher_failed && events.rearm))
            && let Some(signal) = &self.signal
        {
            signal.queue(events);
        }
    }

    fn record_reimport(&mut self, result: Result<ReimportReport>, refresh: Result<()>) {
        match result {
            Ok(report) => {
                self.reimport_notice
                    .assets
                    .extend(report.assets.iter().cloned());
                self.reimport_notice.status = PreviewRefresh::Pending;
                self.outcome = Outcome::Reimported(report);
                if let Err(error) = refresh {
                    self.watch_warning =
                        Some(format!("Reimport published. Refresh assets: {error:#}"));
                }
            }
            Err(error) => self.failure(error),
        }
    }

    pub fn inspect_reimport(&self, source: &Path) -> Result<impl Serialize> {
        let source = source::portable_path(source)?;
        Ok(reimport::plan(&self.index, &source))
    }

    pub(super) fn start_reimport_review(&mut self) -> Result<()> {
        ensure!(self.job.is_none(), "An asset job is already running");
        let root = self.root.clone();
        let index = self.index.clone();
        self.job = Some(Job::start(JobKind::ReviewReimport, move |progress| {
            let fresh = index::scan(
                &root,
                &index,
                &Changes::source(Path::new("source")),
                progress,
            )?;
            let review = reimport::review_sources(&fresh);
            progress.check()?;
            Ok(JobResult::ReimportReviewed(review))
        })?);
        Ok(())
    }

    pub(super) fn start_reimport_changed(&mut self, plan: ChangedPlan) -> Result<()> {
        let root = self.root.clone();
        let index = self.index.clone();
        let cooker = self.form.cooker_path();
        self.start_reimport_job(move |progress| {
            reimport::stage_changed(&root, &index, plan, cooker, progress)
        })
    }

    pub fn start_reimport(&mut self, request: ReimportRequest) -> Result<()> {
        request.validate()?;
        let root = self.root.clone();
        let index = self.index.clone();
        self.start_reimport_job(move |progress| reimport::stage(&root, &index, request, progress))
    }

    fn start_reimport_job(
        &mut self,
        stage: impl FnOnce(&JobProgress) -> Result<StagedReimport> + Send + 'static,
    ) -> Result<()> {
        ensure!(self.job.is_none(), "An asset job is already running");
        self.job = Some(Job::start(JobKind::Reimport, move |progress| {
            Ok(JobResult::Reimported(stage(progress)?))
        })?);
        self.outcome = Outcome::Ready;
        Ok(())
    }
}
