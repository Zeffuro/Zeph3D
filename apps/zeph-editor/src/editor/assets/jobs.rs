use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc::{self, Receiver},
    },
    time::Duration,
};

use anyhow::{Result, ensure};
use serde::Serialize;

use super::{
    import::StagedImport,
    index::Index,
    intake::{ImportPlacement, StagedIntake},
    material_preview::MeshPreview,
    reimport::{SourceReview, StagedReimport},
    relocation::StagedMove,
    thumbnail::Thumbnail,
    watch::Subscriptions,
};

static WORKERS: AtomicUsize = AtomicUsize::new(0);
const MAX_WORKERS: usize = 8;

#[derive(Debug)]
pub(super) struct WorkersBusy;

impl std::fmt::Display for WorkersBusy {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Previous asset jobs are still finishing. Try again shortly.")
    }
}

impl std::error::Error for WorkersBusy {}

#[cfg(test)]
thread_local! {
    static REFUSE_NEXT_START: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JobKind {
    Scan,
    Import,
    BindClips,
    Intake,
    SourceIntake,
    PlaceModel,
    PlaceImage,
    ReviewReimport,
    Reimport,
    Move,
    Thumbnail,
    MeshPreview,
    Folder,
}

impl JobKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scan => "Indexing assets",
            Self::BindClips => "Adding compatible animation clips",
            Self::Import => "Cooking asset",
            Self::Intake => "Copying and cooking dropped assets",
            Self::SourceIntake => "Importing source files",
            Self::PlaceModel => "Importing model for viewport placement",
            Self::PlaceImage => "Importing texture for UI canvas placement",
            Self::ReviewReimport => "Finding changed source dependents",
            Self::Reimport => "Recooking source dependents",
            Self::Move => "Preparing asset move",
            Self::Thumbnail => "Loading thumbnail",
            Self::MeshPreview => "Loading mesh preview",
            Self::Folder => "Reading folder",
        }
    }
}

pub(super) enum JobResult {
    Scanned {
        index: Result<Arc<Index>>,
        watcher: Option<Result<Subscriptions>>,
    },
    Imported(StagedImport),
    BoundClips(super::clip_binding::BoundClips),
    Intake {
        intake: Box<StagedIntake>,
        placement: Option<ImportPlacement>,
    },
    ReimportReviewed(SourceReview),
    Reimported(StagedReimport),
    Moved(StagedMove),
    Thumbnail(Thumbnail),
    MeshPreview(MeshPreview),
    Folder(super::files::Folder),
}

struct ActiveCook {
    child: Child,
    lease: Option<tempfile::NamedTempFile>,
}

impl Drop for ActiveCook {
    fn drop(&mut self) {
        self.lease.take();
        // Give the cooker time to reap its encoder before stopping a custom or stuck tool.
        for _ in 0..20 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub(super) struct JobProgress {
    pub texture_prompt: Mutex<Option<super::texture_policy::Prompt>>,
    cook: Mutex<Option<ActiveCook>>,
    cancelled: AtomicBool,
    processed: AtomicUsize,
}

impl JobProgress {
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }

    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Asset job cancelled");
        Ok(())
    }

    pub fn advance(&self) {
        self.processed.fetch_add(1, Relaxed);
    }

    pub fn processed(&self) -> usize {
        self.processed.load(Relaxed)
    }

    pub fn run_child(
        &self,
        command: &mut Command,
        scratch: &Path,
        monitor: impl Fn() -> Result<()>,
    ) -> Result<ExitStatus> {
        let lease = tempfile::NamedTempFile::new_in(scratch)?;
        {
            let mut active = self.cook.lock().unwrap();
            self.check()?;
            ensure!(active.is_none(), "Cooker already running");
            let child = command.env("ZEPH_COOK_LEASE", lease.path()).spawn()?;
            *active = Some(ActiveCook {
                child,
                lease: Some(lease),
            });
        }
        let result = (|| loop {
            self.check()?;
            monitor()?;
            {
                let mut active = self.cook.lock().unwrap();
                self.check()?;
                if let Some(status) = active.as_mut().unwrap().child.try_wait()? {
                    return Ok(status);
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        })();
        self.finish_cook();
        result
    }

    fn finish_cook(&self) {
        let mut active = self.cook.lock().unwrap();
        drop(active.take());
    }

    fn cancel(&self) -> bool {
        let first = !self.cancelled.swap(true, Relaxed);
        if let Some(active) = self.cook.lock().unwrap().as_mut() {
            active.lease.take();
        }
        first
    }
}

pub(super) struct Job {
    pub kind: JobKind,
    pub progress: Arc<JobProgress>,
    pub result: Receiver<Result<JobResult>>,
}

impl Job {
    pub fn start(
        kind: JobKind,
        run: impl FnOnce(&JobProgress) -> Result<JobResult> + Send + 'static,
    ) -> Result<Self> {
        #[cfg(test)]
        if REFUSE_NEXT_START.replace(false) {
            return Err(WorkersBusy.into());
        }
        WORKERS
            .try_update(Relaxed, Relaxed, |count| {
                (count < MAX_WORKERS).then_some(count + 1)
            })
            .map_err(|_| WorkersBusy)?;
        let slot = WorkerSlot;
        let progress = Arc::new(JobProgress::default());
        let worker_progress = progress.clone();
        let (send, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("zeph-asset-job".into())
            .spawn(move || {
                let result = run(&worker_progress);
                drop(slot);
                let _ = send.send(result);
            })?;
        Ok(Self {
            kind,
            progress,
            result,
        })
    }

    pub fn cancel(&self) -> bool {
        self.progress.cancel()
    }

    #[cfg(test)]
    pub fn refuse_next_start() {
        REFUSE_NEXT_START.set(true);
    }
}

struct WorkerSlot;

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Relaxed);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
        self.progress.finish_cook();
    }
}

pub(super) fn project_root(path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize()?;
    ensure!(path.is_dir(), "Project root must be a directory");
    Ok(path)
}

pub(super) fn check_regular(path: &Path) -> Result<()> {
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file() && path.canonicalize()? == path,
        "{} must be a regular project file without symlinks",
        path.display()
    );
    Ok(())
}

pub(super) fn require_absent(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(_) => anyhow::bail!("Asset path {} already exists", path.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_job_revokes_lease_and_reaps_cooker_without_worker_poll() {
        const CHILD: &str = "ZEPH_TEST_LEASE_CHILD";
        if let Some(marker) = std::env::var_os(CHILD) {
            let lease = PathBuf::from(std::env::var_os("ZEPH_COOK_LEASE").unwrap());
            assert!(lease.is_file());
            std::fs::write(&marker, "ready").unwrap();
            for _ in 0..500 {
                if !lease.exists() {
                    std::fs::write(marker, "stopped").unwrap();
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("Lease stayed active");
        }

        let scratch = tempfile::tempdir().unwrap();
        let marker = scratch.path().join("state");
        let progress = Arc::new(JobProgress::default());
        let job = Job {
            kind: JobKind::Import,
            progress: progress.clone(),
            result: mpsc::channel().1,
        };
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .arg("dropping_job_revokes_lease_and_reaps_cooker_without_worker_poll")
            .env(CHILD, &marker)
            .stdout(std::process::Stdio::null());
        std::thread::scope(|scope| {
            let (resume, paused) = mpsc::channel::<()>();
            let path = scratch.path();
            let worker = scope.spawn(move || {
                progress.run_child(&mut command, path, || {
                    let _ = paused.recv_timeout(Duration::from_secs(10));
                    Ok(())
                })
            });
            for _ in 0..500 {
                if std::fs::read(&marker).is_ok_and(|s| s == b"ready") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(job);
            assert_eq!(std::fs::read(&marker).unwrap(), b"stopped");
            let _ = resume.send(());
            assert!(worker.join().unwrap().is_err());
        });
    }
}
