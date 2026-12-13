use std::{
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_pack::Receipt;
use zeph_streamline::{Configuration, ExportPolicy};

use self::{
    job::{Job, JobInspection},
    player::{Player, PlayerInspection},
    view::Form,
};

mod batch;
mod job;
mod player;
mod presets;
mod readiness;
mod view;

pub(super) use batch::BatchRequest;
pub(super) use presets::{Edit as PresetEdit, Preset, validate_name as validate_preset_name};
pub(super) use readiness::Target;

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Profile {
    #[default]
    Standalone,
    Checked,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Mode {
    Preflight,
    Export {
        output: PathBuf,
        #[serde(default)]
        profile: Profile,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replace: bool,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    #[serde(default)]
    pub player: PathBuf,
    pub mode: Mode,
    #[serde(default)]
    pub nvidia: ExportPolicy,
    #[serde(default)]
    pub target: Target,
    #[serde(default)]
    pub player_blake3: Option<String>,
    #[serde(default)]
    pub resume: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PlayBackend {
    #[default]
    ProjectDefault,
    NativeVulkan,
    Direct3d12,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LaunchRequest {
    pub scene: Option<String>,
    pub frames: Option<u32>,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub graphics_preset: zeph_render::settings::GraphicsPreset,
}

pub(super) enum Action {
    Start(Request),
    StartBatch(BatchRequest),
    EditPreset(PresetEdit),
    Cancel,
    #[cfg(windows)]
    BrowseOutput,
    OpenPackageFolder,
    OpenOutput(PathBuf),
    OpenBranding,
    Launch(LaunchRequest),
    StopPlayer,
}

#[derive(Clone, Serialize)]
struct Snapshot {
    source: PathBuf,
    revision: u64,
    mode: Mode,
    nvidia: ExportPolicy,
    #[serde(skip_serializing_if = "Target::is_current")]
    target: Target,
    #[serde(skip_serializing_if = "Option::is_none")]
    player_blake3: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    resume: bool,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, Serialize)]
struct Outcome {
    #[serde(flatten)]
    snapshot: Snapshot,
    status: Status,
    receipt: Option<Receipt>,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
struct Package {
    #[serde(flatten)]
    snapshot: Snapshot,
    receipt: Receipt,
}

struct PackageLaunch {
    request: Option<LaunchRequest>,
    check: JoinHandle<Result<PathBuf>>,
}

#[derive(Serialize)]
pub(super) struct Inspection {
    job: Option<JobInspection>,
    result: Option<Outcome>,
    package: Option<Package>,
    player: Option<PlayerInspection>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    checking_package: bool,
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    batch: Option<batch::Inspection>,
}

#[derive(Default)]
pub(super) struct Exporter {
    job: Option<Job>,
    result: Option<Outcome>,
    package: Option<Package>,
    player: Player,
    package_launch: Option<PackageLaunch>,
    error: Option<String>,
    batch: Option<batch::Batch>,
    form: Form,
    pub source_backend: PlayBackend,
    pub source_preset: zeph_render::settings::GraphicsPreset,
}

impl Exporter {
    pub fn reset_form(&mut self) {
        self.form = Form::default();
    }

    pub fn inspect(&self) -> Inspection {
        Inspection {
            job: self.job.as_ref().map(Job::inspect),
            result: self.result.clone(),
            package: self.package.clone(),
            player: self.player.inspect().cloned(),
            checking_package: self.checking_package(),
            error: self.error.clone(),
            batch: self.batch.as_ref().map(batch::Batch::inspect),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn start(
        &mut self,
        source: PathBuf,
        manifest: Vec<u8>,
        revision: u64,
        request: Request,
    ) -> Result<()> {
        self.poll();
        self.check_export_idle()?;
        request
            .target
            .validate_delivery(request.player_blake3.as_deref())?;
        let snapshot = Snapshot {
            source,
            revision,
            mode: request.mode,
            nvidia: request.nvidia,
            target: request.target,
            player_blake3: request.player_blake3,
            resume: request.resume,
        };
        self.job = Some(Job::start(snapshot, manifest.into(), request.player, None)?);
        self.batch = None;
        self.form.clear_readiness();
        self.result = None;
        self.error = None;
        Ok(())
    }

    pub fn poll(&mut self) {
        self.player.poll();
        if self.job.as_ref().is_some_and(Job::is_finished) {
            let result = self.job.take().expect("finished export job").finish();
            if let Some(receipt) = &result.receipt
                && receipt.output.is_some()
                && (receipt.evidence.target.local()
                    || !self
                        .batch
                        .as_ref()
                        .is_some_and(batch::Batch::has_local_package))
            {
                self.package = Some(Package {
                    snapshot: result.snapshot.clone(),
                    receipt: receipt.clone(),
                });
            }
            if let Some(batch) = &mut self.batch {
                batch.record_outcome(result.clone());
            }
            self.form.clear_readiness();
            self.result = Some(result);
            self.start_next_target();
        }
    }

    pub fn cancel(&self) -> bool {
        self.job.as_ref().is_some_and(Job::cancel)
    }

    pub fn open_package_folder(&mut self) -> Result<()> {
        let output = self
            .package
            .as_ref()
            .and_then(|package| package.receipt.output.as_deref())
            .context("No package has been exported")?;
        ensure!(
            output.is_dir(),
            "Package folder is missing: {}",
            output.display()
        );
        crate::platform::open_document(output)?;
        self.error = None;
        Ok(())
    }

    pub fn launch(&mut self, request: LaunchRequest) -> Result<()> {
        let path = Player::package_path(self.package_to_launch()?)?;
        self.player.launch(&path, request)?;
        self.error = None;
        Ok(())
    }

    pub fn start_package_launch(&mut self, request: LaunchRequest) -> Result<()> {
        let receipt = self.package_to_launch()?;
        if !receipt.checked_player {
            return self.launch(request);
        }
        let receipt = receipt.clone();
        let check = thread::Builder::new()
            .name("zeph-package-launch".into())
            .spawn(move || Player::package_path(&receipt))
            .context("Start package verification")?;
        self.package_launch = Some(PackageLaunch {
            request: Some(request),
            check,
        });
        self.error = None;
        Ok(())
    }

    pub fn checking_package(&self) -> bool {
        self.package_launch.is_some()
    }

    pub fn poll_package_launch(&mut self, can_launch: bool) {
        if !can_launch && let Some(launch) = &mut self.package_launch {
            launch.request = None;
        }
        if self
            .package_launch
            .as_ref()
            .is_some_and(|job| job.check.is_finished())
        {
            let PackageLaunch { request, check } = self
                .package_launch
                .take()
                .expect("finished package verification");
            let Some(request) = request else {
                return;
            };
            let result = check
                .join()
                .map_err(|_| anyhow::anyhow!("Package verification stopped unexpectedly"))
                .and_then(|path| self.player.launch(&path?, request));
            if let Err(error) = result {
                self.record_error(error);
            }
        }
    }

    fn package_to_launch(&mut self) -> Result<&Receipt> {
        self.player.poll();
        self.check_player_idle()?;
        let receipt = &self
            .package
            .as_ref()
            .context("Export a standalone package first")?
            .receipt;
        ensure!(
            receipt.evidence.target.local(),
            "This package requires a native runner"
        );
        ensure!(
            !receipt.checked_player || !self.is_busy(),
            "Wait for the export job to finish before running a Checked package"
        );
        Ok(receipt)
    }

    fn check_export_idle(&self) -> Result<()> {
        ensure!(!self.is_busy(), "An export job is already running");
        ensure!(
            !self.checking_package(),
            "Wait for package verification to finish before exporting"
        );
        Ok(())
    }

    pub fn stop_player(&mut self) -> bool {
        self.package_launch
            .as_mut()
            .and_then(|launch| launch.request.take())
            .is_some()
            || self.player.stop()
    }

    fn check_player_idle(&self) -> Result<()> {
        ensure!(
            !self.checking_package(),
            "The Checked package is already being verified"
        );
        ensure!(
            !self.player_running(),
            "A standalone player is already running"
        );
        Ok(())
    }

    pub fn check_source_player(&self) -> Result<()> {
        self.check_player_idle()?;
        Player::source_executable()?;
        Ok(())
    }

    pub fn launch_source(
        &mut self,
        project: &Path,
        scene: String,
        config: Option<Configuration>,
    ) -> Result<Option<String>> {
        self.player.poll();
        self.check_player_idle()?;
        let backend = match self.source_backend {
            PlayBackend::ProjectDefault
                if cfg!(all(windows, target_arch = "x86_64")) && config.is_some() =>
            {
                PlayBackend::Direct3d12
            }
            selected => selected,
        };
        self.player
            .launch_source(project, scene, backend, self.source_preset, config)
    }

    pub fn source_player_error(&self) -> Option<&str> {
        let player = self.player.inspect()?;
        player.project.as_ref()?;
        player.error.as_deref()
    }

    pub fn player_running(&self) -> bool {
        self.player.is_running()
    }

    pub fn record_error(&mut self, error: anyhow::Error) {
        self.error = Some(format!("{error:#}"));
    }
}

fn adjacent_player(editor: &Path) -> PathBuf {
    editor.with_file_name(format!("zeph-player{}", std::env::consts::EXE_SUFFIX))
}

#[cfg(test)]
mod tests {
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    use super::*;

    #[test]
    fn export_package_check_cancellation_prevents_launch_and_overlapping_checks() -> Result<()> {
        let (release, permit) = mpsc::channel();
        let mut exporter = Exporter {
            package_launch: Some(PackageLaunch {
                request: Some(LaunchRequest::default()),
                check: thread::spawn(move || {
                    permit.recv()?;
                    anyhow::bail!("A cancelled verification result must be ignored")
                }),
            }),
            ..Default::default()
        };
        assert!(exporter.stop_player());
        assert!(exporter.checking_package());
        assert!(exporter.check_export_idle().is_err());
        assert!(exporter.check_player_idle().is_err());
        release.send(())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while exporter.checking_package() {
            ensure!(
                Instant::now() < deadline,
                "The package checker did not finish"
            );
            exporter.poll_package_launch(true);
            thread::sleep(Duration::from_millis(1));
        }
        assert!(exporter.player.inspect().is_none());
        assert!(exporter.error.is_none());
        assert!(exporter.check_export_idle().is_ok());
        assert!(exporter.check_player_idle().is_ok());
        Ok(())
    }
}
