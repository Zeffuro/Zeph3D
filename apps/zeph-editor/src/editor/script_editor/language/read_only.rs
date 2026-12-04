use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use anyhow::{Result, ensure};
use eframe::egui;
use serde_json::json;
use url::Url;

use super::{Diagnostics, OpenDocuments, Overlay, Server, WorkerReply};

pub(super) struct Check {
    uri: Url,
    source: Arc<str>,
    revision: u64,
    overlays: Vec<Overlay>,
}

impl Check {
    pub(super) fn new(uri: &Url, source: &Arc<str>, revision: u64, open: &OpenDocuments) -> Self {
        Self {
            uri: uri.clone(),
            source: source.clone(),
            revision,
            overlays: open
                .sources
                .iter()
                .filter(|(path, _)| *path != uri)
                .map(|(uri, text)| Overlay {
                    uri: uri.clone(),
                    text: text.clone(),
                })
                .collect(),
        }
    }
}

pub(super) fn start(
    executable: &Path,
    root: &Path,
    cancelled: &Arc<AtomicBool>,
    results: &mpsc::Sender<Result<WorkerReply, String>>,
    ctx: &egui::Context,
) -> Option<mpsc::Sender<Check>> {
    let (send, requests) = mpsc::channel();
    let executable = executable.to_owned();
    let root = root.to_owned();
    let cancelled = cancelled.clone();
    let results = results.clone();
    let ctx = ctx.clone();
    thread::Builder::new()
        .name("luau-read-only".into())
        .spawn(move || {
            if let Err(error) = run(executable, root, &requests, &cancelled, &results, &ctx)
                && !cancelled.load(Ordering::Relaxed)
            {
                let _ = results.send(Ok(WorkerReply::DiagnosticsUnavailable(format!(
                    "Read-only property checks unavailable: {error:#}"
                ))));
                ctx.request_repaint();
            }
        })
        .ok()?;
    Some(send)
}

fn run(
    executable: PathBuf,
    root: PathBuf,
    requests: &mpsc::Receiver<Check>,
    cancelled: &Arc<AtomicBool>,
    results: &mpsc::Sender<Result<WorkerReply, String>>,
    ctx: &egui::Context,
) -> Result<()> {
    let Ok(first) = requests.recv() else {
        return Ok(());
    };
    if cancelled.load(Ordering::Relaxed) {
        return Ok(());
    }
    // The new Luau solver enforces property access modifiers but loses contextual
    // types through generic callback aliases in the bundled server.
    let mut server = Server::start_read_only_checks(&executable, &root, cancelled.clone())?;
    ensure!(server.diagnostic_provider, "Luau server has no diagnostics");
    let mut open = OpenDocuments::default();
    for pending in std::iter::once(first).chain(requests.iter()) {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let Check {
            uri,
            source,
            revision,
            overlays,
        } = requests.try_iter().last().unwrap_or(pending);
        open.sync(&mut server, &uri, &source, revision, overlays)?;
        let report = server.request(
            "textDocument/diagnostic",
            json!({
                "textDocument": {"uri": uri.as_str()}
            }),
        )?;
        let checks = Diagnostics::read_only(revision, &source, report);
        if results
            .send(Ok(WorkerReply::ReadOnlyDiagnostics(checks)))
            .is_err()
        {
            break;
        }
        ctx.request_repaint();
    }
    Ok(())
}
