use std::{
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_pack::{Phase, Progress, Receipt};

use super::{
    Mode, Outcome, Profile, Snapshot, Status, adjacent_player, batch::ProjectInputs,
    readiness::check_player_for,
};

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const INSTALLING: u8 = 2;
const FINISHED: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
    Running,
    Cancelling,
    Installing,
    Finishing,
}

#[derive(Default)]
struct Shared {
    state: AtomicU8,
    progress: Mutex<Option<Progress>>,
}

impl Shared {
    fn advance(&self, progress: Progress) -> Result<()> {
        let mut latest = self.progress.lock().expect("export progress lock");
        if progress.phase == Phase::Install {
            ensure!(
                self.state
                    .compare_exchange(RUNNING, INSTALLING, Relaxed, Relaxed)
                    .is_ok(),
                "Export cancelled"
            );
        } else {
            ensure!(self.state.load(Relaxed) != CANCELLED, "Export cancelled");
        }
        *latest = Some(progress);
        Ok(())
    }

    fn finish(&self, result: Result<Receipt>) -> Completion {
        if self.state.swap(FINISHED, Relaxed) == CANCELLED {
            Completion::Cancelled
        } else {
            Completion::Finished(result.map(Box::new))
        }
    }

    fn cancel(&self) -> bool {
        self.state
            .compare_exchange(RUNNING, CANCELLED, Relaxed, Relaxed)
            .is_ok()
    }

    fn observe(&self) -> (State, Option<Progress>) {
        let progress = self.progress.lock().expect("export progress lock");
        let state = match self.state.load(Relaxed) {
            RUNNING => State::Running,
            CANCELLED => State::Cancelling,
            INSTALLING => State::Installing,
            FINISHED => State::Finishing,
            _ => unreachable!("export state"),
        };
        (state, *progress)
    }
}

enum Completion {
    Cancelled,
    Finished(Result<Box<Receipt>>),
}

#[derive(Serialize)]
pub(super) struct JobInspection {
    #[serde(flatten)]
    pub snapshot: Snapshot,
    pub state: State,
    pub progress: Option<Progress>,
}

pub(super) struct Job {
    snapshot: Snapshot,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<Completion>>,
}

impl Job {
    pub fn start(
        snapshot: Snapshot,
        manifest: Arc<[u8]>,
        player: PathBuf,
        inputs: Option<Arc<ProjectInputs>>,
    ) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let worker_shared = shared.clone();
        let worker_snapshot = snapshot.clone();
        let thread = thread::Builder::new()
            .name("zeph-export".into())
            .spawn(move || {
                let result = execute(
                    &worker_snapshot,
                    &manifest,
                    &player,
                    &worker_shared,
                    inputs.as_deref(),
                );
                worker_shared.finish(result)
            })
            .context("Start export worker")?;
        Ok(Self {
            snapshot,
            shared,
            thread: Some(thread),
        })
    }

    pub fn inspect(&self) -> JobInspection {
        let (state, progress) = self.shared.observe();
        JobInspection {
            snapshot: self.snapshot.clone(),
            state,
            progress,
        }
    }

    pub fn cancel(&self) -> bool {
        self.shared.cancel()
    }

    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_some_and(JoinHandle::is_finished)
    }

    pub fn finish(mut self) -> Outcome {
        let (status, receipt, error) = match self.thread.take().expect("export worker").join() {
            Ok(Completion::Cancelled) => (Status::Cancelled, None, None),
            Ok(Completion::Finished(Ok(receipt))) => (Status::Succeeded, Some(*receipt), None),
            Ok(Completion::Finished(Err(error))) => {
                (Status::Failed, None, Some(format!("{error:#}")))
            }
            Err(_) => (Status::Failed, None, Some("Export worker panicked".into())),
        };
        Outcome {
            snapshot: self.snapshot.clone(),
            status,
            receipt,
            error,
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.cancel();
            let _ = thread.join();
        }
    }
}

fn execute(
    snapshot: &Snapshot,
    manifest: &[u8],
    player: &Path,
    shared: &Shared,
    inputs: Option<&ProjectInputs>,
) -> Result<Receipt> {
    snapshot
        .target
        .validate_delivery(snapshot.player_blake3.as_deref())?;
    let root = snapshot
        .source
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .context("Source manifest has no project directory")?;
    let player = player_path(root, player)?;
    check_player_for(&player, snapshot.target).with_context(|| {
        format!(
            "Choose a compatible player executable ({})",
            player.display()
        )
    })?;
    let output;
    let mode = match &snapshot.mode {
        Mode::Preflight => zeph_pack::Mode::Preflight,
        Mode::Export {
            output: path,
            profile,
            replace,
        } => {
            output = resolve_path(root, path)?;
            let verify = *profile == Profile::Checked && snapshot.target.package_target().local();
            if *replace {
                zeph_pack::Mode::Replace {
                    output: &output,
                    verify,
                }
            } else {
                zeph_pack::Mode::Export {
                    output: &output,
                    verify,
                }
            }
        }
    };
    let profile = match &snapshot.mode {
        Mode::Preflight => None,
        Mode::Export {
            profile: Profile::Checked,
            ..
        } => Some("checked"),
        Mode::Export {
            profile: Profile::Standalone,
            ..
        } => Some("standalone"),
    };
    zeph_pack::export::execute_delivery_checking_project(
        zeph_pack::Request {
            project_root: root,
            manifest,
            player: &player,
            mode,
        },
        zeph_pack::NvidiaExport {
            policy: snapshot.nvidia,
            cache: None,
        },
        zeph_pack::Delivery {
            target: snapshot.target.package_target(),
            expected_player_hash: snapshot.player_blake3.as_deref(),
            profile,
            resume: snapshot.resume,
        },
        |inventory| inputs.map_or(Ok(()), |inputs| inputs.check(inventory)),
        |progress| shared.advance(progress),
    )
}

pub(super) fn player_path(root: &Path, player: &Path) -> Result<PathBuf> {
    if player.as_os_str().is_empty() {
        Ok(adjacent_player(
            &std::env::current_exe().context("Locate editor executable")?,
        ))
    } else {
        resolve_path(root, player)
    }
}

pub(super) fn resolve_path(root: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "A path is required");
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    ensure!(
        !matches!(
            path.components().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        ),
        "Use an absolute path or a path relative to the project directory"
    );
    Ok(root.join(path))
}

#[cfg(test)]
mod tests {
    use super::super::Target;
    use super::*;

    #[test]
    fn export_targets_validate_the_player_before_staging() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (target, foreign_header) = if cfg!(windows) {
            (Target::Windows, b"\x7fELF".as_slice())
        } else if cfg!(target_os = "macos") {
            (Target::Macos, b"MZ".as_slice())
        } else {
            (Target::Linux, b"MZ".as_slice())
        };
        let player = root.path().join("player");
        std::fs::write(&player, foreign_header)?;
        let mut snapshot = Snapshot {
            source: root.path().join("game.project.json"),
            revision: 0,
            mode: Mode::Preflight,
            nvidia: Default::default(),
            target,
            player_blake3: None,
            resume: false,
        };
        let shared = Shared::default();
        let explicit = execute(&snapshot, &[], &player, &shared, None).unwrap_err();
        assert!(format!("{explicit:#}").contains("Choose a compatible player executable"));
        assert_eq!(shared.observe().1, None);

        snapshot.target = Target::CurrentHost;
        let default = execute(&snapshot, &[], &player, &shared, None).unwrap_err();
        assert!(format!("{default:#}").contains("Choose a compatible player executable"));
        assert_eq!(shared.observe().1, None);
        Ok(())
    }

    fn install() -> Progress {
        Progress {
            phase: Phase::Install,
            completed_files: 2,
            staged_bytes: 4096,
        }
    }

    #[test]
    fn cancellation_before_install_rejects_the_boundary() {
        let shared = Shared::default();
        assert!(shared.cancel());
        let result = shared.advance(install());
        assert!(result.is_err());
        assert_eq!(shared.observe().1, None);
        assert!(matches!(
            shared.finish(Err(result.unwrap_err())),
            Completion::Cancelled
        ));
    }

    #[test]
    fn installation_owns_the_boundary_and_preserves_install_errors() {
        let shared = Shared::default();
        shared.advance(install()).unwrap();
        assert!(!shared.cancel());
        assert_eq!(shared.observe().1, Some(install()));
        assert!(matches!(
            shared.finish(Err(anyhow::anyhow!("output already exists"))),
            Completion::Finished(Err(_))
        ));
        assert!(!shared.cancel());
    }
}
