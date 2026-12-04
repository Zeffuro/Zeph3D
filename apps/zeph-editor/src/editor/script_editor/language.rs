use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use eframe::egui;
use serde_json::{Value, json};
use url::Url;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

use diagnostics::Diagnostics;
use protocol::{Completion, Source, Token};
use transport::Server;

use super::DIAGNOSTIC_IDLE;

mod definition;
mod diagnostics;
mod hover;
mod protocol;
#[cfg(feature = "luau")]
mod read_only;
mod rename;
mod transport;
mod view;
pub(super) use definition::Location;
#[cfg(test)]
pub(super) use rename::RenameRange;
pub(super) use rename::{RenameFileEdits, RenamePosition, RenameTextEdit};
#[cfg(feature = "wasm")]
pub(super) use view::snippet_layout;
pub(super) use view::{char_to_byte, source_id};

#[cfg(test)]
mod tests;

const TYPING_DELAY: Duration = Duration::from_millis(140);

enum PendingDiagnostics {
    Opened(Instant),
    Edited(Instant),
}

impl PendingDiagnostics {
    fn ready_at(&self, idle: Duration) -> Instant {
        match *self {
            Self::Opened(time) => time,
            Self::Edited(time) => time + idle,
        }
    }
}

struct PendingCompletion {
    cursor: usize,
    ready_at: Instant,
}

#[derive(Default)]
pub(super) struct Language {
    worker: Option<Worker>,
    reply: Option<Analysis>,
    property_reply: Option<Analysis>,
    property_catalog: view::PropertyCatalog,
    diagnostics: Option<Diagnostics>,
    shader_diagnostics: view::ShaderDiagnostics,
    revision: u64,
    caret: Option<usize>,
    token_revision: Option<u64>,
    pending_completion: Option<PendingCompletion>,
    pending_at: Option<Instant>,
    pending_diagnostics: Option<PendingDiagnostics>,
    diagnostic_idle: Option<Duration>,
    requested_cursor: Option<(u64, usize)>,
    error: Option<String>,
    diagnostics_error: Option<String>,
    selected: usize,
    completion_menu: bool,
    tried_bundled: bool,
    rust_enabled: Option<bool>,
    rust_crate: Option<PathBuf>,
    overlays: Vec<Overlay>,
    rename: rename::Rename,
    rename_supported: bool,
    navigation: view::Navigation,
    outline: view::Outline,
    definition: definition::Definition,
    hover: hover::Hover,
    hover_supported: bool,
    pub(super) bracket_colors: Option<bool>,
}

impl Language {
    pub(super) fn set_diagnostic_idle(&mut self, delay: Duration) {
        self.diagnostic_idle = Some(delay);
    }

    pub(super) fn diagnostic_idle(&self) -> Duration {
        self.diagnostic_idle.unwrap_or(DIAGNOSTIC_IDLE)
    }

    fn start_bundled(&mut self, root: &Path, ctx: &egui::Context) {
        if std::mem::replace(&mut self.tried_bundled, true) {
            return;
        }
        if self.worker.is_none() && transport::bundled_executable().is_some() {
            self.start(root, ctx);
        }
    }

    pub(super) fn invalidate(&mut self, fresh_document: bool) {
        self.revision = self.revision.wrapping_add(1);
        self.reply = None;
        self.diagnostics = None;
        self.close_completions();
        self.definition.clear();
        self.cancel_rename();
        self.hover.clear();
        let now = Instant::now();
        self.pending_at = Some(
            now + if fresh_document {
                Duration::ZERO
            } else {
                TYPING_DELAY
            },
        );
        self.pending_diagnostics = Some(if fresh_document {
            PendingDiagnostics::Opened(now)
        } else {
            PendingDiagnostics::Edited(now)
        });
        if fresh_document {
            self.navigation.clear();
            self.caret = None;
        }
    }

    fn start(&mut self, root: &Path, ctx: &egui::Context) {
        let project = transport::find_executable().map(|executable| ServerProject::Luau {
            executable,
            root: root.to_owned(),
        });
        self.start_worker(project, ctx);
    }

    fn use_rust_crate(&mut self, root: &Path, ctx: &egui::Context) {
        if self.rust_crate.as_deref() == Some(root) {
            return;
        }
        self.worker = None;
        self.reset_hover_worker();
        self.rename_supported = false;
        self.error = None;
        self.diagnostics_error = None;
        self.rust_crate = Some(root.to_owned());
        self.refresh_analysis();
        if *self
            .rust_enabled
            .get_or_insert_with(transport::rust_available)
        {
            self.start_worker(Ok(ServerProject::Rust(root.to_owned())), ctx);
        }
    }

    pub(super) fn discard_rust_overlay(&mut self, root: &Path) {
        if self.rust_crate.as_deref() == Some(root) && self.worker.is_some() {
            // rust-analyzer reloads the disk version asynchronously after didClose.
            self.worker = None;
            self.reset_hover_worker();
            self.rename_supported = false;
            self.rust_crate = None;
            self.refresh_analysis();
        }
    }

    pub(super) fn set_overlays<'a>(&mut self, files: impl Iterator<Item = (&'a Path, &'a str)>) {
        let overlays: Vec<_> = files
            .filter_map(|(path, text)| {
                if text.len() > MAX_SCRIPT_SOURCE_BYTES {
                    return None;
                }
                Some(Overlay {
                    uri: Url::from_file_path(path).ok()?,
                    text: Arc::from(text),
                })
            })
            .collect();
        if self.overlays != overlays {
            self.overlays = overlays;
            self.refresh_analysis();
        }
    }

    fn start_worker(&mut self, project: Result<ServerProject>, ctx: &egui::Context) {
        match project.and_then(|project| Worker::start(project, ctx.clone())) {
            Ok(worker) => {
                self.worker = Some(worker);
                self.reset_hover_worker();
                self.rename_supported = false;
                self.error = None;
                self.diagnostics_error = None;
                self.token_revision = None;
                self.refresh_analysis();
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn refresh_analysis(&mut self) {
        self.invalidate(false);
        let now = Instant::now();
        self.pending_at = Some(now);
        self.pending_diagnostics = Some(PendingDiagnostics::Opened(now));
    }

    fn poll(&mut self) {
        let Some(worker) = &self.worker else { return };
        let mut failure = None;
        while let Ok(response) = worker.replies.try_recv() {
            match response {
                Ok(WorkerReply::Analysis(mut reply)) if reply.revision == self.revision => {
                    if reply.cursor.map(|cursor| (reply.revision, cursor)) != self.requested_cursor
                    {
                        reply.completions.clear();
                    } else if reply.completions.is_empty() {
                        self.requested_cursor = None;
                    }
                    if self.property_reply.is_none() {
                        self.selected = 0;
                    }
                    self.reply = Some(reply);
                }
                Ok(WorkerReply::Diagnostics(diagnostics))
                    if diagnostics.revision == self.revision =>
                {
                    self.diagnostics = Some(diagnostics);
                }
                #[cfg(feature = "luau")]
                Ok(WorkerReply::ReadOnlyDiagnostics(checks))
                    if checks.revision == self.revision =>
                {
                    if let Some(primary) = &mut self.diagnostics {
                        primary.extend(checks);
                    }
                }
                Ok(WorkerReply::DiagnosticsUnavailable(error)) => {
                    self.diagnostics_error = Some(error)
                }
                Ok(WorkerReply::Definition { request, result }) => {
                    self.definition.receive(request, result);
                }
                Ok(WorkerReply::RenameSupported) => self.rename_supported = true,
                Ok(WorkerReply::Rename { request, result }) => {
                    self.rename.receive(request, result);
                }
                Ok(WorkerReply::HoverSupported) => self.hover_supported = true,
                Ok(WorkerReply::Hover(result)) => self.hover.receive(result),
                Ok(_) => {}
                Err(error) => failure = Some(error),
            }
        }
        if let Some(error) = failure {
            self.worker = None;
            self.reset_hover_worker();
            self.rename_supported = false;
            self.reply = None;
            self.diagnostics = None;
            self.close_completions();
            self.definition.worker_stopped();
            self.rename.worker_stopped();
            self.error = Some(error);
        }
    }

    fn update(&mut self, path: &Path, text: &str, ctx: &egui::Context) {
        self.update_at(path, text, ctx, Instant::now());
    }

    fn update_at(&mut self, path: &Path, text: &str, ctx: &egui::Context, now: Instant) {
        if self.worker.is_none() || text.len() > MAX_SCRIPT_SOURCE_BYTES {
            return;
        }
        self.update_definition(path, text, ctx);
        self.update_rename(path, text, ctx);
        let mut diagnostics_at = self
            .pending_diagnostics
            .as_ref()
            .map(|pending| pending.ready_at(self.diagnostic_idle()));
        let completion_at = self
            .pending_completion
            .as_ref()
            .map(|pending| pending.ready_at);
        let cursor = self
            .pending_completion
            .as_ref()
            .filter(|pending| pending.ready_at <= now)
            .map(|pending| pending.cursor);
        let analyze = self.token_revision != Some(self.revision)
            && [self.pending_at, diagnostics_at]
                .into_iter()
                .flatten()
                .any(|ready| ready <= now);
        if cursor.is_some() || analyze {
            let Ok(uri) = Url::from_file_path(path) else {
                self.error = Some("Cannot address the script source file".into());
                self.pending_at = None;
                self.pending_diagnostics = None;
                self.close_completions();
                return;
            };
            let job = Job {
                uri,
                text: text.to_owned(),
                revision: self.revision,
                cursor,
                overlays: self.overlays.clone(),
            };
            if self.submit(Work::Analyze(job), ctx) {
                self.pending_at = None;
                self.token_revision = Some(self.revision);
                if cursor.is_some() {
                    self.pending_completion = None;
                }
                self.requested_cursor = cursor.map(|cursor| (self.revision, cursor));
            }
        }
        if self.token_revision == Some(self.revision)
            && diagnostics_at.is_some_and(|ready| ready <= now)
            && self.submit(Work::Diagnose(self.revision), ctx)
        {
            self.pending_diagnostics = None;
            diagnostics_at = None;
        }
        if let Some(ready) = [self.pending_at, diagnostics_at, completion_at]
            .into_iter()
            .flatten()
            .filter(|&ready| ready > now)
            .min()
        {
            ctx.request_repaint_after(ready - now);
        }
        self.update_hover(ctx, now);
    }

    fn submit(&mut self, job: Work, ctx: &egui::Context) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        match worker.jobs.try_send(job) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) => {
                ctx.request_repaint_after(Duration::from_millis(30));
                false
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.poll();
                if self.worker.is_some() {
                    self.worker = None;
                    self.reset_hover_worker();
                    self.rename_supported = false;
                    self.close_completions();
                    self.definition.worker_stopped();
                    self.rename.worker_stopped();
                    self.error = Some("Script language server stopped".into());
                }
                false
            }
        }
    }

    fn complete_at(&mut self, cursor: usize) {
        self.queue_completion(cursor, Instant::now(), true);
    }

    fn complete_after_typing(&mut self, cursor: usize, immediate: bool) {
        let now = Instant::now();
        let ready_at = if immediate {
            now
        } else {
            self.pending_at.unwrap_or(now + TYPING_DELAY)
        };
        self.queue_completion(cursor, ready_at, false);
    }

    fn queue_completion(&mut self, cursor: usize, ready_at: Instant, menu: bool) {
        self.close_completions();
        self.pending_completion = Some(PendingCompletion { cursor, ready_at });
        self.completion_menu = menu;
    }

    fn close_completions(&mut self) {
        self.property_reply = None;
        self.pending_completion = None;
        self.requested_cursor = None;
        self.completion_menu = false;
        if let Some(reply) = &mut self.reply {
            reply.completions.clear();
        }
    }
}

struct Job {
    uri: Url,
    text: String,
    revision: u64,
    cursor: Option<usize>,
    overlays: Vec<Overlay>,
}

#[derive(Clone, PartialEq, Eq)]
struct Overlay {
    uri: Url,
    text: Arc<str>,
}

enum Work {
    Analyze(Job),
    Diagnose(u64),
    Define {
        request: u64,
        job: Job,
    },
    Rename {
        request: u64,
        job: Job,
        new_name: String,
    },
    Hover(hover::Probe),
}

struct Analysis {
    revision: u64,
    cursor: Option<usize>,
    source: Arc<str>,
    tokens: Vec<Token>,
    completions: Vec<Completion>,
}

enum WorkerReply {
    Analysis(Analysis),
    Diagnostics(Diagnostics),
    #[cfg(feature = "luau")]
    ReadOnlyDiagnostics(Diagnostics),
    DiagnosticsUnavailable(String),
    Definition {
        request: u64,
        result: Result<Vec<Location>>,
    },
    RenameSupported,
    Rename {
        request: u64,
        result: Result<Vec<RenameFileEdits>>,
    },
    HoverSupported,
    Hover(Vec<hover::Section>),
}

struct Worker {
    jobs: mpsc::SyncSender<Work>,
    replies: mpsc::Receiver<Result<WorkerReply, String>>,
    cancelled: Arc<AtomicBool>,
}

enum ServerProject {
    Luau { executable: PathBuf, root: PathBuf },
    Rust(PathBuf),
}

impl ServerProject {
    fn connect(self, cancelled: Arc<AtomicBool>) -> Result<Server> {
        match self {
            Self::Luau { executable, root } => Server::start(&executable, &root, cancelled),
            Self::Rust(root) => Server::start_rust(&root, cancelled),
        }
    }
}

impl Worker {
    fn start(project: ServerProject, ctx: egui::Context) -> Result<Self> {
        let (jobs, requests) = mpsc::sync_channel(1);
        let (results, replies) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        thread::Builder::new()
            .name("script-language".into())
            .spawn(move || {
                if let Err(error) = run(project, stop.clone(), requests, &results, &ctx)
                    && !stop.load(Ordering::Relaxed)
                {
                    let _ = results.send(Err(format!("{error:#}")));
                    ctx.request_repaint();
                }
            })
            .context("Start script language worker")?;
        Ok(Self {
            jobs,
            replies,
            cancelled,
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn run(
    project: ServerProject,
    cancelled: Arc<AtomicBool>,
    requests: mpsc::Receiver<Work>,
    results: &mpsc::Sender<Result<WorkerReply, String>>,
    ctx: &egui::Context,
) -> Result<()> {
    #[cfg(feature = "luau")]
    let read_only = match &project {
        ServerProject::Luau { executable, root } => {
            read_only::start(executable, root, &cancelled, results, ctx)
        }
        ServerProject::Rust(_) => None,
    };
    let mut server = project.connect(cancelled.clone())?;
    for (supported, reply) in [
        (server.hover_provider, WorkerReply::HoverSupported),
        (server.rename_provider, WorkerReply::RenameSupported),
    ] {
        if supported && results.send(Ok(reply)).is_err() {
            return Ok(());
        }
        if supported {
            ctx.request_repaint();
        }
    }
    let mut open = OpenDocuments::default();
    let mut analyzed_source = None;
    while let Ok(work) = requests.recv() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let reply = match work {
            Work::Analyze(job) => {
                let reply = analyze(&mut server, &mut open, job)?;
                analyzed_source = Some(Arc::clone(&reply.source));
                WorkerReply::Analysis(reply)
            }
            Work::Define { request, job } => {
                let result = definition::lookup(&mut server, &mut open, job);
                WorkerReply::Definition { request, result }
            }
            Work::Rename {
                request,
                job,
                new_name,
            } => {
                let result = rename::lookup(&mut server, &mut open, job, new_name);
                WorkerReply::Rename { request, result }
            }
            Work::Hover(probe) => WorkerReply::Hover(hover::lookup(&mut server, &open, probe)?),
            Work::Diagnose(revision) => {
                let (Some((uri, current)), Some(source)) = (&open.active, &analyzed_source) else {
                    continue;
                };
                if !server.diagnostic_provider || *current != revision {
                    continue;
                }
                match server.request(
                    "textDocument/diagnostic",
                    json!({
                        "textDocument": {"uri": uri.as_str()}
                    }),
                ) {
                    Ok(report) => {
                        let reply =
                            WorkerReply::Diagnostics(Diagnostics::parse(revision, source, report));
                        if results.send(Ok(reply)).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                        #[cfg(feature = "luau")]
                        if let Some(read_only) = &read_only {
                            let _ =
                                read_only.send(read_only::Check::new(uri, source, revision, &open));
                        }
                        continue;
                    }
                    Err(error) => {
                        server.diagnostic_provider = false;
                        WorkerReply::DiagnosticsUnavailable(format!(
                            "Script diagnostics unavailable: {error:#}"
                        ))
                    }
                }
            }
        };
        if results.send(Ok(reply)).is_err() {
            break;
        }
        ctx.request_repaint();
    }
    Ok(())
}

#[derive(Default)]
struct OpenDocuments {
    active: Option<(Url, u64)>,
    sources: HashMap<Url, Arc<str>>,
    versions: HashMap<Url, u64>,
}

impl OpenDocuments {
    fn sync(
        &mut self,
        server: &mut Server,
        uri: &Url,
        text: &Arc<str>,
        revision: u64,
        overlays: Vec<Overlay>,
    ) -> Result<()> {
        let mut wanted: HashMap<_, _> = overlays
            .into_iter()
            .map(|file| (file.uri, file.text))
            .collect();
        wanted.insert(uri.clone(), Arc::clone(text));
        for previous in self
            .sources
            .keys()
            .filter(|path| !wanted.contains_key(*path))
        {
            server.notify(
                "textDocument/didClose",
                json!({"textDocument": {"uri": previous.as_str()}}),
            )?;
            self.versions.remove(previous);
        }
        for (path, contents) in &wanted {
            let Some(previous) = self.sources.get(path) else {
                server.notify("textDocument/didOpen", json!({
                    "textDocument": {"uri": path.as_str(), "version": revision, "text": contents.as_ref(), "languageId": server.document_language()},
                }))?;
                self.versions.insert(path.clone(), revision);
                continue;
            };
            if previous != contents {
                self.change(server, path, contents, revision)?;
            }
        }
        self.sources = wanted;
        self.active = Some((uri.clone(), revision));
        Ok(())
    }

    fn change(
        &mut self,
        server: &mut Server,
        uri: &Url,
        text: &Arc<str>,
        revision: u64,
    ) -> Result<()> {
        let version = self
            .versions
            .get(uri)
            .map_or(revision, |&version| revision.max(version.saturating_add(1)));
        server.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": uri.as_str(), "version": version},
                "contentChanges": [{"text": text.as_ref()}],
            }),
        )?;
        self.versions.insert(uri.clone(), version);
        self.sources.insert(uri.clone(), Arc::clone(text));
        Ok(())
    }
}

fn analyze(server: &mut Server, open: &mut OpenDocuments, job: Job) -> Result<Analysis> {
    let Job {
        uri,
        text,
        revision,
        cursor,
        overlays,
    } = job;
    let document = json!({"uri": uri.as_str()});
    let text: Arc<str> = Arc::from(text);
    open.sync(server, &uri, &text, revision, overlays)?;
    let source = Source::new(&text);
    let completions = if let Some((cursor, position)) =
        cursor.and_then(|cursor| source.position(cursor).map(|pos| (cursor, pos)))
    {
        let response = server.request(
            "textDocument/completion",
            json!({
                "textDocument": &document, "position": position, "context": {"triggerKind": 1},
            }),
        )?;
        protocol::completions(&source, cursor, response)
    } else {
        Vec::new()
    };
    let semantic = if server.legend.is_empty() {
        Value::Null
    } else {
        server.request(
            "textDocument/semanticTokens/full",
            json!({"textDocument": document}),
        )?
    };
    let tokens = protocol::tokens(&source, &server.legend, semantic);
    Ok(Analysis {
        revision,
        cursor,
        source: text,
        tokens,
        completions,
    })
}
