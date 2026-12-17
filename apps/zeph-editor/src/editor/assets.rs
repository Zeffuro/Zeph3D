mod browse;
mod clip_binding;
mod files;
mod grid;
mod import;
mod index;
mod intake;
mod jobs;
mod material_preview;
mod picker;
mod queued_file_drops;
mod reimport;
mod reimport_browser;
mod relocation;
mod row_actions;
mod runtime_move;
mod runtime_ui_font;
#[cfg(feature = "wasm")]
mod rust;
mod script;
#[cfg(feature = "wasm")]
pub(super) use rust::PluginDestination;
mod source;
pub(super) mod source_import;
mod source_review_tool;
mod starter_player;
mod texture_policy;
mod thumbnail;
mod view;
mod watch;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod watch_tests;

use std::{
    cell::RefCell,
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, mpsc::TryRecvError},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, AssetKind, ContentHash};
use zeph_render::editing::EditSession;

pub(super) use import::ImportRequest;
#[cfg(test)]
pub(super) use intake::IntakeDisposition;
pub(super) use intake::{
    ImportDestination, ImportPlacement, PlacementIntake, file_drop_target, is_model_source,
    is_texture_source,
};
#[cfg(target_os = "linux")]
pub(super) use intake::{WaylandFileDrops, capture_x11_file_drop, invalidate_wayland_file_drops};
pub(super) use picker::AssetPicker;
pub(super) use reimport::ReimportRequest;
pub(super) use reimport_browser::PreviewRefresh;
pub(super) use relocation::MoveRequest;
pub(super) use runtime_ui_font::{STARTER_FONT, starter_font_atlas};

#[derive(Clone)]
pub(super) struct DraggedAsset {
    pub id: AssetId,
    pub kind: BrowserKind,
    pub project_root: PathBuf,
}

use index::{DependencyDetail, Index};
use jobs::{Job, JobKind, JobResult};
use thumbnail::{ThumbnailEntry, thumbnail_texture};

const MAX_QUERY: usize = 256;
const MAX_PAGE: usize = 200;
const MAX_DETAIL: usize = 64;
const THUMBNAILS: usize = 24;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BrowserKind {
    Mesh,
    Texture,
    Animation,
    Environment,
    Font,
    Audio,
    Script,
    Plugin,
    RuntimeUi,
    Shader,
    Source,
    Cooked,
}

impl BrowserKind {
    const ALL: [Self; 12] = [
        Self::Mesh,
        Self::Texture,
        Self::Animation,
        Self::Environment,
        Self::Font,
        Self::Audio,
        Self::Script,
        Self::Plugin,
        Self::RuntimeUi,
        Self::Shader,
        Self::Source,
        Self::Cooked,
    ];
    const IMPORT_TYPES: [Self; 5] = [
        Self::Mesh,
        Self::Texture,
        Self::Animation,
        Self::Environment,
        Self::Font,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Mesh => "Mesh",
            Self::Texture => "Texture",
            Self::Animation => "Animation",
            Self::Environment => "HDR Environment",
            Self::Font => "Font",
            Self::Audio => "Audio",
            Self::Script => "Script",
            Self::Plugin => "Plugin",
            Self::RuntimeUi => "Runtime UI",
            Self::Shader => "Surface Shader",
            Self::Source => "Other source",
            Self::Cooked => "Unrecognized cooked asset",
        }
    }

    fn is_cooked(self) -> bool {
        matches!(
            self,
            Self::Mesh | Self::Texture | Self::Animation | Self::Environment | Self::Font
        )
    }

    fn accepts_import(self, path: &Path) -> bool {
        self.accepts_import_extension(&source::extension(path))
    }

    fn accepts_import_extension(self, extension: &str) -> bool {
        matches!(
            (self, extension),
            (Self::Mesh, "gltf" | "glb")
                | (Self::Texture, "ktx2" | "png" | "jpg" | "jpeg")
                | (Self::Animation, "json" | "gltf" | "glb")
                | (Self::Environment, "hdr" | "png" | "jpg" | "jpeg")
                | (Self::Font, "ttf" | "otf")
        )
    }

    fn import_kind(path: &Path) -> Option<Self> {
        Self::import_kind_for_extension(&source::extension(path))
    }

    fn import_kind_for_extension(extension: &str) -> Option<Self> {
        Self::IMPORT_TYPES
            .into_iter()
            .find(|kind| kind.accepts_import_extension(extension))
    }

    fn import_namespace(self) -> Option<(AssetKind, &'static str)> {
        match self {
            Self::Mesh => Some((AssetKind::Mesh, "mesh")),
            Self::Texture => Some((AssetKind::Texture, "texture")),
            Self::Animation => Some((AssetKind::Animation, "anim")),
            Self::Environment => Some((AssetKind::Environment, "environment")),
            Self::Font => Some((AssetKind::Font, "font")),
            _ => None,
        }
    }
}

impl From<AssetKind> for BrowserKind {
    fn from(kind: AssetKind) -> Self {
        match kind {
            AssetKind::Mesh => Self::Mesh,
            AssetKind::Texture => Self::Texture,
            AssetKind::Animation => Self::Animation,
            AssetKind::Environment => Self::Environment,
            AssetKind::Font => Self::Font,
        }
    }
}

pub(super) struct AssetBrowser {
    root: PathBuf,
    pub(super) ask_mesh_textures: bool,
    texture_settings: texture_policy::Panel,
    index: Arc<Index>,
    job: Option<Job>,
    file_drops: VecDeque<queued_file_drops::QueuedFileDrop>,
    clip_binding: Option<Result<clip_binding::BoundClips, String>>,
    imported_placement: Option<Result<(ImportPlacement, PlacementIntake), String>>,
    signal: Option<Arc<watch::Signal>>,
    watcher: Option<watch::Subscriptions>,
    watch_warning: Option<String>,
    scan_generation: u64,
    script_save_generation: u64,
    import_owner: Option<&'static str>,
    outcome: Outcome,
    query: String,
    kind: Option<BrowserKind>,
    visible: Vec<usize>,
    folder: String,
    visible_in_area: Vec<usize>,
    generated_texture_count: usize,
    show_generated_textures: bool,
    area: browse::Area,
    layout: view::Layout,
    details_open: bool,
    reimport_review: Option<view::ReimportReview>,
    source_reimport_actions: Option<reimport::SourceReimportActions>,
    source_review_tool: source_review_tool::Review,
    reimport_notice: reimport_browser::Notice,
    files: files::Browser,
    selected: Option<PathBuf>,
    select_after_scan: Option<PathBuf>,
    reveal_after_scan: bool,
    scroll_to_selection: bool,
    thumbnails: RefCell<VecDeque<ThumbnailEntry>>,
    atlas_thumbnail: RefCell<Option<ThumbnailEntry>>,
    attempted_thumbnail: Option<(PathBuf, ContentHash)>,
    grid_thumbnails: RefCell<grid::Thumbnails>,
    mesh_preview: material_preview::Preview,
    form: view::ImportForm,
    move_form: Option<(AssetId, String)>,
    move_warning: Option<String>,
    #[cfg(test)]
    drawn_rows: usize,
}

#[derive(Serialize)]
#[serde(tag = "state", content = "message", rename_all = "snake_case")]
enum Outcome {
    Ready,
    Imported(String),
    Intake(intake::IntakeReport),
    Reimported(reimport::ReimportReport),
    Moved(String),
    Cancelled,
    Failed(String),
}

pub(super) use row_actions::AssetSceneAction;

impl AssetBrowser {
    pub(super) fn take_finished_source_intake(&mut self) -> source_import::Completed {
        match &mut self.outcome {
            Outcome::Intake(report) => std::mem::take(&mut report.source_files),
            _ => source_import::Completed::default(),
        }
    }

    #[cfg(test)]
    pub fn new(root: &Path) -> Self {
        Self::open(root, None)
    }

    pub fn watched(root: &Path, repaint: Option<egui::Context>) -> Self {
        Self::open(root, Some(watch::Signal::new(repaint)))
    }

    fn open(root: &Path, signal: Option<Arc<watch::Signal>>) -> Self {
        let mut browser = Self::with_index(root, Index::default());
        browser.signal = signal;
        if let Err(error) = browser.refresh()
            && !(browser.signal.is_some() && error.is::<jobs::WorkersBusy>())
        {
            browser.failure(error);
        }
        browser
    }

    fn with_index(root: &Path, index: Index) -> Self {
        let mut browser = Self {
            root: root.into(),
            ask_mesh_textures: false,
            texture_settings: Default::default(),
            index: Arc::new(index),
            job: None,
            file_drops: VecDeque::new(),
            imported_placement: None,
            clip_binding: None,
            signal: None,
            watcher: None,
            watch_warning: None,
            scan_generation: 0,
            script_save_generation: 0,
            import_owner: None,
            outcome: Outcome::Ready,
            query: String::new(),
            kind: None,
            visible: Vec::new(),
            folder: String::new(),
            visible_in_area: Vec::new(),
            generated_texture_count: 0,
            show_generated_textures: false,
            area: browse::Area::Assets,
            layout: view::Layout::List,
            details_open: false,
            reimport_review: None,
            source_reimport_actions: None,
            source_review_tool: source_review_tool::Review::default(),
            reimport_notice: reimport_browser::Notice::default(),
            files: files::Browser::default(),
            selected: None,
            select_after_scan: None,
            reveal_after_scan: false,
            scroll_to_selection: false,
            thumbnails: RefCell::default(),
            atlas_thumbnail: RefCell::default(),
            attempted_thumbnail: None,
            grid_thumbnails: RefCell::default(),
            mesh_preview: material_preview::Preview::default(),
            form: view::ImportForm::default(),
            move_form: None,
            move_warning: None,
            #[cfg(test)]
            drawn_rows: 0,
        };
        browser.rebuild_visible();
        browser
    }

    #[cfg(test)]
    pub(super) fn scale_fixture(count: usize) -> Result<Self> {
        Ok(Self::with_index(
            Path::new(""),
            Index::scale_fixture(count)?,
        ))
    }

    #[cfg(test)]
    pub(super) fn scale_stats(&self) -> (usize, usize, usize) {
        (
            self.visible.len(),
            self.drawn_rows,
            self.index.retained_bytes_estimate,
        )
    }

    #[cfg(test)]
    pub(super) fn scale_selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    #[cfg(test)]
    pub fn poll(&mut self) -> bool {
        self.poll_inner(None)
    }

    pub(super) fn poll_with_session(&mut self, session: &mut EditSession) -> bool {
        self.poll_inner(Some(session))
    }

    fn poll_inner(&mut self, session: Option<&mut EditSession>) -> bool {
        let files_changed = self.files.poll();
        let thumbnail_changed = self.poll_grid_thumbnail() | self.mesh_preview.poll();
        let Some(job) = &self.job else {
            return self.refresh_if_changed() || files_changed || thumbnail_changed;
        };
        let mut result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return files_changed || thumbnail_changed,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Asset worker stopped")),
        };
        let job = self.job.take().expect("active job");
        self.import_owner = None;
        let mut watcher_failed = false;
        if let Ok(JobResult::Scanned { watcher, .. }) = &mut result
            && let Some(result) = watcher.take()
        {
            match result {
                Ok(watcher) => {
                    self.watcher = Some(watcher);
                    self.watch_warning = None;
                }
                Err(error) => {
                    watcher_failed = true;
                    self.watch_warning = Some(format!("{error:#}"));
                }
            }
        }
        let cancelled = job.progress.cancelled();
        if job.kind == JobKind::Scan {
            self.finish_reimport_scan(
                !cancelled && matches!(&result, Ok(JobResult::Scanned { index: Ok(_), .. })),
                watcher_failed,
            );
        }
        if cancelled {
            self.outcome = Outcome::Cancelled;
            return true;
        }
        match result {
            Ok(JobResult::Scanned {
                index: Ok(index), ..
            }) => {
                self.scan_generation = self.scan_generation.saturating_add(1);
                let selected_id = self.selected_index().and_then(|row| {
                    let file = &self.index.files[row];
                    let id = file.id.as_ref()?;
                    self.index
                        .movable(row)
                        .then_some((id, file.kind.is_cooked()))
                });
                let selected = if let Some(path) = self.select_after_scan.take() {
                    Some(path)
                } else if let Some((id, cooked)) = selected_id {
                    index
                        .move_row(id, cooked)
                        .map(|row| index.files[row].path.clone())
                } else {
                    self.selected.take()
                };
                self.selected = selected.filter(|path| index.find(path).is_some());
                self.index = index;
                self.mesh_preview.awaiting_index = false;
                self.rebuild_visible();
                if std::mem::take(&mut self.reveal_after_scan)
                    && let Some(number) = self.selected_index()
                {
                    self.reveal_selected_row(number);
                }
                self.attempted_thumbnail = None;
                self.grid_thumbnails.get_mut().clear_failures();
                self.queue_selected_thumbnail();
            }
            Ok(JobResult::Imported(import)) => match import.install() {
                Ok(id) => {
                    self.select_after_scan = Some(Path::new("assets").join(id.relative_path()));
                    self.reveal_after_scan = true;
                    if let Err(error) = self.refresh() {
                        self.failure(error);
                    } else {
                        self.outcome = Outcome::Imported(id.to_string());
                    }
                }
                Err(error) => self.failure(error),
            },
            Ok(JobResult::BoundClips(binding)) => self.clip_binding = Some(Ok(binding)),
            Ok(JobResult::Intake { intake, placement }) => {
                let report = intake.install();
                if let Some(target) = placement {
                    self.imported_placement = Some(report.placement(target, &self.root));
                }
                if let Some(path) = report.selection_path() {
                    self.select_after_scan = Some(path);
                    self.reveal_after_scan = true;
                    if let Err(error) = self.refresh() {
                        self.watch_warning = Some(format!("Refresh assets: {error:#}"));
                    }
                }
                self.outcome = Outcome::Intake(report);
            }
            Ok(JobResult::ReimportReviewed(plan)) => {
                self.reimport_review = Some(view::ReimportReview::new(plan));
            }
            Ok(JobResult::Reimported(batch)) => self.publish_reimport(batch, session),
            Ok(JobResult::Moved(moved)) => match moved.install() {
                Ok((id, destination, warning)) => {
                    self.mesh_preview.invalidate();
                    self.select_after_scan = Some(destination);
                    self.move_warning = warning;
                    if let Err(error) = self.refresh() {
                        self.failure(error);
                    } else {
                        self.outcome = Outcome::Moved(id.to_string());
                    }
                }
                Err(error) => self.failure(error),
            },
            Ok(JobResult::Thumbnail(thumbnail)) => {
                self.cache_thumbnail(thumbnail);
                self.queue_selected_thumbnail();
            }
            Ok(JobResult::Folder(_)) => unreachable!("file browser owns its folder jobs"),
            Ok(JobResult::MeshPreview(_)) => unreachable!("mesh preview owns its jobs"),
            Ok(JobResult::Scanned {
                index: Err(error), ..
            })
            | Err(error) => {
                if matches!(job.kind, JobKind::PlaceModel | JobKind::PlaceImage) {
                    self.imported_placement = Some(Err(format!("{error:#}")));
                }
                if job.kind == JobKind::BindClips {
                    self.clip_binding = Some(Err(format!("{error:#}")));
                }
                self.failure(error);
            }
        }
        true
    }

    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn meshes(&self) -> &Arc<[AssetId]> {
        &self.index.meshes
    }

    pub fn animations(&self) -> &Arc<[AssetId]> {
        &self.index.animations
    }

    pub fn plugins(&self) -> &Arc<[AssetId]> {
        &self.index.plugins
    }

    pub fn environments(&self) -> &Arc<[AssetId]> {
        &self.index.environments
    }

    pub fn textures(&self) -> &Arc<[AssetId]> {
        &self.index.textures
    }

    pub fn decal_textures(&self) -> &Arc<[AssetId]> {
        &self.index.decal_textures
    }

    pub fn decal_data_textures(&self) -> &Arc<[AssetId]> {
        &self.index.decal_data_textures
    }

    pub fn fonts(&self) -> &Arc<[AssetId]> {
        &self.index.fonts
    }

    pub fn refresh(&mut self) -> Result<()> {
        self.refresh_with_changes(watch::Changes::default())
    }

    fn refresh_with_changes(&mut self, mut changes: watch::Changes) -> Result<()> {
        ensure!(self.job.is_none(), "An asset job is already running");
        if let Some(pending) = self.signal.as_ref().and_then(|signal| signal.take(false)) {
            changes.combine(pending);
        }
        self.start_scan(changes, true)?;
        self.outcome = Outcome::Ready;
        Ok(())
    }

    fn refresh_if_changed(&mut self) -> bool {
        let Some(changes) = self.signal.as_ref().and_then(|signal| signal.take(true)) else {
            return false;
        };
        if let Err(error) = self.start_scan(changes, false)
            && !error.is::<jobs::WorkersBusy>()
        {
            self.failure(error);
        }
        true
    }

    fn start_scan(&mut self, changes: watch::Changes, explicit: bool) -> Result<()> {
        let root = self.root.clone();
        let previous = self.index.clone();
        let watcher_active = self
            .watcher
            .as_ref()
            .is_some_and(watch::Subscriptions::active);
        let watch = self
            .signal
            .as_ref()
            .filter(|_| {
                changes.rearm || (explicit && (!watcher_active || self.watch_warning.is_some()))
            })
            .cloned();
        let rearm_on_retry = watch.is_some();
        let changes = Arc::new(changes);
        let worker_changes = changes.clone();
        let job = Job::start(JobKind::Scan, move |progress| {
            let watcher = watch.map(|signal| watch::subscribe(&root, signal));
            let index = index::scan(&root, &previous, &worker_changes, progress).map(Arc::new);
            Ok(JobResult::Scanned { index, watcher })
        });
        self.job = Some(match job {
            Ok(job) => job,
            Err(error) => {
                if let Some(signal) = &self.signal {
                    let mut changes = Arc::unwrap_or_clone(changes);
                    changes.rearm |= rearm_on_retry;
                    signal.queue(changes);
                }
                return Err(error);
            }
        });
        Ok(())
    }

    pub fn repaint_context(&self) -> Option<egui::Context> {
        self.signal.as_ref().and_then(|signal| signal.context())
    }

    pub fn start_import(&mut self, request: ImportRequest) -> Result<()> {
        ensure!(self.job.is_none(), "An asset job is already running");
        request.validate()?;
        let root = self.root.clone();
        self.job = Some(Job::start(JobKind::Import, move |progress| {
            Ok(JobResult::Imported(import::stage(
                &root, request, progress,
            )?))
        })?);
        self.outcome = Outcome::Ready;
        Ok(())
    }

    pub fn start_move(&mut self, request: MoveRequest) -> Result<()> {
        ensure!(self.job.is_none(), "An asset job is already running");
        request.validate()?;
        let cooked = request.is_cooked();
        let row = self.index.move_row(&request.id, cooked).with_context(|| {
            format!(
                "Asset {} has no usable indexed file. Refresh the browser.",
                request.id
            )
        })?;
        let file = &self.index.files[row];
        let file = file.clone();
        let root = self.root.clone();
        self.job = Some(Job::start(JobKind::Move, move |progress| {
            let moved = if cooked {
                let hash = file.hash.context("Cooked asset has no content hash")?;
                relocation::stage(&root, &file.path, hash, request, progress)?
            } else {
                relocation::stage_runtime(&root, &file, request, progress)?
            };
            Ok(JobResult::Moved(moved))
        })?);
        self.move_warning = None;
        self.outcome = Outcome::Ready;
        Ok(())
    }

    pub fn start_registered_import(
        &mut self,
        id: &'static str,
        request: ImportRequest,
    ) -> Result<()> {
        self.start_import(request)?;
        self.import_owner = Some(id);
        Ok(())
    }

    pub fn cancel_unregistered_import(&self, available: impl FnOnce(&str) -> bool) {
        if self.import_owner.is_some_and(|id| !available(id)) {
            self.cancel();
        }
    }

    pub fn cancel(&self) -> bool {
        self.job.as_ref().is_some_and(Job::cancel)
    }

    pub fn set_filter(&mut self, query: String, kind: Option<BrowserKind>) -> Result<()> {
        ensure!(
            query.len() <= MAX_QUERY,
            "Asset search is limited to {MAX_QUERY} bytes"
        );
        if self.query != query || self.kind != kind {
            self.query = query;
            self.kind = kind;
            self.rebuild_visible();
        }
        Ok(())
    }

    pub(super) fn project_search_assets(
        &self,
    ) -> impl Iterator<Item = (&Path, Option<&AssetId>, BrowserKind)> {
        self.index
            .files
            .iter()
            .filter(|file| !file.source)
            .map(|file| (file.path.as_path(), file.id.as_ref(), file.kind))
    }

    pub(super) fn reveal_search_asset(&mut self, path: PathBuf) -> Result<()> {
        let row = self
            .index
            .find(&path)
            .context("Asset is outside the current index")?;
        self.select(Some(path))?;
        self.reveal_selected_row(row);
        Ok(())
    }

    pub fn select(&mut self, path: Option<PathBuf>) -> Result<()> {
        if let Some(path) = &path {
            ensure!(
                self.index.find(path).is_some(),
                "Asset {} is outside the current index",
                path.display()
            );
        }
        self.select_after_scan = None;
        self.reveal_after_scan = false;
        self.scroll_to_selection = false;
        if self.selected != path {
            self.selected = path;
            self.move_form = None;
            self.attempted_thumbnail = None;
            self.queue_selected_thumbnail();
        }
        Ok(())
    }

    pub fn inspect(&self, offset: usize, limit: usize) -> impl Serialize + '_ {
        let selected = self.selected_index().map(|number| {
            let file = &self.index.files[number];
            Selected {
                row: self.row(number),
                error: file.error.as_deref().or(self.index.identity_error(number)),
                dependencies: self.index.detail(number).take(MAX_DETAIL).collect(),
                dependency_count: file.dependencies.len(),
                thumbnail: self.thumbnail_key().and_then(|(path, hash)| {
                    self.thumbnails.borrow().iter().find_map(|entry| {
                        (entry.thumbnail.path == path && entry.thumbnail.hash == hash)
                            .then_some(entry.thumbnail.image.size)
                    })
                }),
            }
        });
        Snapshot {
            outcome: &self.outcome,
            preview_refresh: &self.reimport_notice.status,
            move_warning: self.move_warning.as_deref(),
            job: self.job.as_ref().map(|job| JobSnapshot {
                kind: job.kind,
                processed: job.progress.processed(),
                cancelling: job.progress.cancelled(),
            }),
            total: self.index.files.len(),
            matched: self.visible.len(),
            reused: self.index.reused,
            scan_generation: self.scan_generation,
            watcher: WatchSnapshot {
                enabled: self.signal.is_some(),
                active: self
                    .watcher
                    .as_ref()
                    .is_some_and(watch::Subscriptions::active),
                pending: self.signal.as_ref().is_some_and(|signal| signal.pending()),
                warning: self.watch_warning.as_deref(),
            },
            retained_bytes_estimate: self.index.retained_bytes_estimate,
            query: &self.query,
            kind: self.kind,
            rows: self
                .visible
                .iter()
                .skip(offset)
                .take(limit.min(MAX_PAGE))
                .map(|&number| self.row(number))
                .collect(),
            selected,
            diagnostics: &self.index.diagnostics,
            skipped_diagnostics: self.index.skipped_diagnostics,
        }
    }

    fn row(&self, index: usize) -> Row<'_> {
        let file = &self.index.files[index];
        Row {
            path: &file.path,
            id: file.id.as_ref(),
            kind: file.kind,
            source: file.source,
            problems: self.index.problems[index],
        }
    }

    fn rebuild_visible(&mut self) {
        let query = self.query.trim().replace('\\', "/").to_lowercase();
        self.visible.clear();
        self.visible.extend(
            self.index
                .files
                .iter()
                .enumerate()
                .filter(|(_, file)| {
                    self.kind.is_none_or(|kind| file.kind == kind)
                        && file.searchable.contains(&query)
                })
                .map(|(row, _)| row),
        );
        self.rebuild_displayed();
    }

    fn selected_index(&self) -> Option<usize> {
        self.selected
            .as_deref()
            .and_then(|path| self.index.find(path))
    }

    pub(super) fn selected_animation(&self) -> Option<&AssetId> {
        self.animation_at(self.selected_index()?)
    }

    fn animation_at(&self, row: usize) -> Option<&AssetId> {
        let file = &self.index.files[row];
        if file.source
            || file.kind != BrowserKind::Animation
            || file.error.is_some()
            || self.index.identity_error(row).is_some()
        {
            return None;
        }
        file.id.as_ref()
    }

    fn failure(&mut self, error: anyhow::Error) {
        self.outcome = Outcome::Failed(format!("{error:#}"));
    }
}

#[derive(Serialize)]
struct Snapshot<'a> {
    outcome: &'a Outcome,
    #[serde(skip_serializing_if = "PreviewRefresh::is_idle")]
    preview_refresh: &'a PreviewRefresh,
    #[serde(skip_serializing_if = "Option::is_none")]
    move_warning: Option<&'a str>,
    job: Option<JobSnapshot>,
    total: usize,
    matched: usize,
    reused: usize,
    scan_generation: u64,
    watcher: WatchSnapshot<'a>,
    retained_bytes_estimate: usize,
    query: &'a str,
    kind: Option<BrowserKind>,
    rows: Vec<Row<'a>>,
    selected: Option<Selected<'a>>,
    diagnostics: &'a [String],
    skipped_diagnostics: usize,
}

#[derive(Serialize)]
struct WatchSnapshot<'a> {
    enabled: bool,
    active: bool,
    pending: bool,
    warning: Option<&'a str>,
}

#[derive(Serialize)]
struct JobSnapshot {
    kind: JobKind,
    processed: usize,
    cancelling: bool,
}

#[derive(Serialize)]
struct Row<'a> {
    path: &'a Path,
    id: Option<&'a zeph_asset::AssetId>,
    kind: BrowserKind,
    source: bool,
    problems: usize,
}

#[derive(Serialize)]
struct Selected<'a> {
    row: Row<'a>,
    error: Option<&'a str>,
    dependencies: Vec<DependencyDetail<'a>>,
    dependency_count: usize,
    thumbnail: Option<[usize; 2]>,
}
