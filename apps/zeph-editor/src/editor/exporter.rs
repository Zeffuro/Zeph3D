use std::path::{Path, PathBuf};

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

#[derive(Serialize)]
pub(super) struct Inspection {
    job: Option<JobInspection>,
    result: Option<Outcome>,
    package: Option<Package>,
    player: Option<PlayerInspection>,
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
        ensure!(!self.is_busy(), "An export job is already running");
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
        self.job = Some(Job::start(snapshot, manifest.into(), request.player)?);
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
                && (self.batch.is_none()
                    || receipt.evidence.target.local()
                    || self
                        .package
                        .as_ref()
                        .is_none_or(|package| !package.receipt.evidence.target.local()))
            {
                self.package = Some(Package {
                    snapshot: result.snapshot.clone(),
                    receipt: receipt.clone(),
                });
            }
            if let Some(batch) = &mut self.batch {
                if matches!(result.status, Status::Cancelled) {
                    batch.pending.clear();
                }
                batch.outcomes.push(result.clone());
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
        let receipt = self.package.as_ref().map(|package| &package.receipt);
        ensure!(
            receipt.is_none_or(|receipt| receipt.evidence.target.local()),
            "This package requires a native runner"
        );
        self.player.launch(receipt, request)?;
        self.error = None;
        Ok(())
    }

    pub fn stop_player(&mut self) -> bool {
        self.player.stop()
    }

    pub fn check_source_player(&self) -> Result<()> {
        ensure!(
            !self.player_running(),
            "A standalone player is already running"
        );
        Player::source_executable()?;
        Ok(())
    }

    pub fn launch_source(
        &mut self,
        project: &Path,
        scene: String,
        config: Option<Configuration>,
    ) -> Result<Option<String>> {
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
