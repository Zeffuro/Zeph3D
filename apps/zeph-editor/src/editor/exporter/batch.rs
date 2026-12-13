use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_pack::{ContentFile, export::existing_output_directory};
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
    pub(super) skipped: Vec<Snapshot>,
    pub(super) pending: VecDeque<(Snapshot, PathBuf)>,
    manifest: Arc<[u8]>,
    inputs: Arc<ProjectInputs>,
}

#[derive(Default)]
pub(super) struct ProjectInputs(OnceLock<Vec<ContentFile>>);

impl ProjectInputs {
    pub(super) fn check(&self, inventory: &[ContentFile]) -> Result<()> {
        let mut current = inventory.iter().collect::<Vec<_>>();
        current.sort_unstable_by(|left, right| left.path.cmp(&right.path));
        let first = self
            .0
            .get_or_init(|| current.iter().copied().cloned().collect());
        let changed = first
            .iter()
            .zip(current.iter().copied())
            .find_map(|(old, new)| (old != new).then(|| old.path.as_str().min(new.path.as_str())));
        if let Some(path) = changed
            .or_else(|| first.get(current.len()).map(|file| file.path.as_str()))
            .or_else(|| current.get(first.len()).map(|file| file.path.as_str()))
        {
            anyhow::bail!(
                "Project export input {path} changed during this batch. Restart the batch to use the current files."
            );
        }
        Ok(())
    }
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(super) struct Summary {
    pub(super) succeeded: usize,
    pub(super) failed: usize,
    pub(super) cancelled: usize,
    pub(super) skipped: usize,
}

#[derive(Serialize)]
pub(super) struct Inspection {
    pending: usize,
    outcomes: Vec<Outcome>,
    summary: Summary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skipped: Vec<Snapshot>,
}

impl Batch {
    pub(super) fn has_local_package(&self) -> bool {
        self.outcomes
            .iter()
            .filter_map(|outcome| outcome.receipt.as_ref())
            .any(|receipt| receipt.output.is_some() && receipt.evidence.target.local())
    }

    pub fn inspect(&self) -> Inspection {
        Inspection {
            pending: self.pending.len(),
            outcomes: self.outcomes.clone(),
            summary: self.summary(),
            skipped: self.skipped.clone(),
        }
    }

    pub(super) fn record_outcome(&mut self, outcome: Outcome) {
        if matches!(outcome.status, Status::Cancelled) {
            self.skipped
                .extend(self.pending.drain(..).map(|(snapshot, _)| snapshot));
        }
        self.outcomes.push(outcome);
    }

    pub(super) fn summary(&self) -> Summary {
        let mut summary = Summary {
            skipped: self.skipped.len(),
            ..Summary::default()
        };
        for outcome in &self.outcomes {
            match outcome.status {
                Status::Succeeded => summary.succeeded += 1,
                Status::Failed => summary.failed += 1,
                Status::Cancelled => summary.cancelled += 1,
            }
        }
        summary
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
            skipped: Vec::new(),
            pending,
            manifest: manifest.into(),
            inputs: Arc::new(ProjectInputs::default()),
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
        self.check_export_idle()?;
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
            match Job::start(
                snapshot.clone(),
                batch.manifest.clone(),
                player,
                Some(batch.inputs.clone()),
            ) {
                Ok(job) => {
                    self.job = Some(job);
                    break;
                }
                Err(error) => {
                    batch.record_outcome(Outcome {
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
mod tests;
