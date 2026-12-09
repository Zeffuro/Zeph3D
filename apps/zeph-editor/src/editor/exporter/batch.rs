use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_pack::export::existing_output_directory;
use zeph_streamline::ExportPolicy;

use super::{Exporter, Job, Mode, Outcome, Profile, Snapshot, Status, Target, job};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::editor) struct TargetArtifact {
    pub target: Target,
    #[serde(default)]
    pub player: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_blake3: Option<String>,
    #[serde(default)]
    pub nvidia: ExportPolicy,
}

pub(in crate::editor) struct BatchRequest {
    pub output: PathBuf,
    pub profile: Profile,
    pub replace: bool,
    pub resume: bool,
    pub targets: Vec<TargetArtifact>,
}

pub(super) struct Batch {
    pub(super) outcomes: Vec<Outcome>,
    pub(super) pending: VecDeque<(Snapshot, PathBuf)>,
    manifest: Arc<[u8]>,
}

#[derive(Serialize)]
pub(super) struct Inspection {
    pending: usize,
    outcomes: Vec<Outcome>,
}

impl Batch {
    pub fn inspect(&self) -> Inspection {
        Inspection {
            pending: self.pending.len(),
            outcomes: self.outcomes.clone(),
        }
    }

    fn new(
        source: PathBuf,
        manifest: Vec<u8>,
        revision: u64,
        request: BatchRequest,
    ) -> Result<Self> {
        let project = source
            .parent()
            .context("Source manifest has no project directory")?;
        ensure!(
            request.targets.len() > 1,
            "Choose at least two targets for a batch"
        );
        validate_unique_targets(request.targets.iter().map(|plan| plan.target))?;
        let output = output_path(project, &request.output)?;
        let output = match fs::create_dir(&output) {
            Ok(()) => output,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                existing_output_directory(&output)?
                    .context("Choose an ordinary batch output folder")?
            }
            Err(error) => {
                return Err(error).with_context(|| format!("Create {}", output.display()));
            }
        };
        let pending = request
            .targets
            .into_iter()
            .map(|plan| {
                let target = plan.target;
                let snapshot = Snapshot {
                    source: source.clone(),
                    revision,
                    mode: Mode::Export {
                        output: output.join(target.package_target().directory()),
                        profile: request.profile.clone(),
                        replace: request.replace,
                    },
                    nvidia: if target.package_target().local() {
                        plan.nvidia
                    } else {
                        ExportPolicy::Omit
                    },
                    target,
                    player_blake3: plan.player_blake3,
                    resume: request.resume,
                };
                (snapshot, Path::new(plan.player.trim()).to_path_buf())
            })
            .collect();
        Ok(Self {
            outcomes: Vec::new(),
            pending,
            manifest: manifest.into(),
        })
    }
}

pub(super) fn validate_unique_targets(targets: impl IntoIterator<Item = Target>) -> Result<()> {
    let mut names = BTreeSet::new();
    for target in targets {
        let platform = target.package_target().directory();
        ensure!(
            names.insert(platform),
            "More than one target exports to {platform}. Remove one of those targets."
        );
    }
    Ok(())
}

pub(super) fn output_path(project: &Path, path: &Path) -> Result<PathBuf> {
    let output = job::resolve_path(project, path)?;
    let parent = output.parent().context("Choose a batch output folder")?;
    let canonical_parent = parent
        .canonicalize()
        .with_context(|| format!("Open batch output parent {}", parent.display()))?;
    ensure!(
        canonical_parent.is_dir(),
        "Batch output parent {} must be a directory",
        parent.display()
    );
    let name = output.file_name().context("Choose a batch output folder")?;
    let output = canonical_parent.join(name);
    Ok(existing_output_directory(&output)?.unwrap_or(output))
}

impl Exporter {
    pub(in crate::editor) fn start_batch(
        &mut self,
        source: PathBuf,
        manifest: Vec<u8>,
        revision: u64,
        request: BatchRequest,
    ) -> Result<()> {
        self.poll();
        ensure!(!self.is_busy(), "An export job is already running");
        self.batch = Some(Batch::new(source, manifest, revision, request)?);
        self.error = None;
        self.result = None;
        self.start_next_target();
        Ok(())
    }

    pub(super) fn start_next_target(&mut self) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        while let Some((snapshot, player)) = batch.pending.pop_front() {
            match Job::start(snapshot.clone(), batch.manifest.clone(), player) {
                Ok(job) => {
                    self.job = Some(job);
                    break;
                }
                Err(error) => {
                    batch.outcomes.push(Outcome {
                        snapshot,
                        status: Status::Failed,
                        receipt: None,
                        error: Some(format!("{error:#}")),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::editor::exporter::{
        presets::Preset,
        readiness::{Check, Report, Verification, write_player_fixture},
    };

    #[cfg(windows)]
    #[test]
    fn export_output_directory_resolves_existing_windows_batch_root() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let output = root.join("delivery");
        fs::create_dir(&output)?;
        assert_eq!(
            output_path(root, Path::new("DELIVERY"))?,
            output.canonicalize()?
        );
        Ok(())
    }

    #[test]
    fn batch_export_readiness_rejects_a_file_as_output_parent() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let parent = root.join("destination");
        fs::create_dir(&parent)?;
        write_player_fixture(
            &root.join("player"),
            Target::CurrentHost,
            cfg!(target_arch = "aarch64"),
        )?;
        let preset = Preset {
            player: "player".into(),
            output: "destination/builds".into(),
            ..Preset::default()
        };
        let inspect = || {
            Report::inspect(
                root,
                &preset,
                false,
                false,
                false,
                true,
                Verification::Header,
            )
        };
        assert!(inspect().can_export());

        fs::remove_dir(&parent)?;
        fs::write(&parent, b"existing file")?;
        let report = inspect();
        assert!(report.can_validate());
        assert!(!report.can_export());
        assert!(matches!(report.destination, Check::Blocked(message)
            if message.contains("must be a directory") && message.contains(&*parent.to_string_lossy())));
        Ok(())
    }

    #[test]
    fn sequential_batch_keeps_a_successful_package_when_the_next_target_fails() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let source = root.join("project.json");
        let assets = root.join("assets");
        fs::create_dir(&assets)?;
        let manifest = br#"{"version":1,"title":"Project","default_scene":"level",
          "scenes":[{"id":"level","title":"Level","background":[0,0,0],
           "geometry":{"type":"entities","entities":[]}}]}"#
            .to_vec();
        fs::write(&source, &manifest)?;
        let player = root.join("local-player");
        super::super::readiness::write_player_fixture(&player, Target::CurrentHost, false)?;
        let foreign = [Target::Windows, Target::Linux, Target::Macos]
            .into_iter()
            .find(|target| !target.package_target().local())
            .unwrap();
        let output = root.join("builds");
        let mut exporter = Exporter::default();
        exporter.start_batch(
            source,
            manifest,
            0,
            BatchRequest {
                output: output.clone(),
                profile: Profile::Standalone,
                replace: false,
                resume: false,
                targets: vec![
                    TargetArtifact {
                        target: Target::CurrentHost,
                        player: player.display().to_string(),
                        player_blake3: None,
                        nvidia: ExportPolicy::Omit,
                    },
                    TargetArtifact {
                        target: foreign,
                        player: String::new(),
                        player_blake3: None,
                        nvidia: ExportPolicy::Omit,
                    },
                ],
            },
        )?;
        let until = Instant::now() + Duration::from_secs(8);
        while exporter.is_busy() && Instant::now() < until {
            exporter.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        ensure!(!exporter.is_busy(), "The export worker did not finish");
        let batch = exporter.batch.as_ref().unwrap();
        assert_eq!(batch.outcomes.len(), 2);
        assert!(matches!(batch.outcomes[0].status, Status::Succeeded));
        assert!(matches!(batch.outcomes[1].status, Status::Failed));
        let successful = output.join(Target::CurrentHost.package_target().directory());
        assert!(successful.join(".zeph-export-receipt.json").is_file());
        assert!(!output.join(foreign.package_target().directory()).exists());
        assert!(
            exporter
                .package
                .as_ref()
                .unwrap()
                .receipt
                .evidence
                .target
                .local()
        );
        Ok(())
    }
}
