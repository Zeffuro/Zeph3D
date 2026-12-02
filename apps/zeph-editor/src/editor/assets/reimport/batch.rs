use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_asset::{AssetId, ContentHash, DependencyKind};

use super::{AffectedAsset, ReimportSources, StagedReimport, stage_candidates, validate_cooker};
use crate::editor::assets::{
    BrowserKind,
    index::{self, DependencyState, Index},
    jobs::{JobProgress, project_root},
    source::GltfInput,
    watch::Changes,
};

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(in crate::editor::assets) struct ChangedPlan {
    pub assets: Vec<ChangedAsset>,
    pub source_count: usize,
    #[serde(skip)]
    inputs: BTreeMap<PathBuf, ContentHash>,
}

impl ChangedPlan {
    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(in crate::editor::assets) struct ChangedAsset {
    pub id: AssetId,
    pub path: PathBuf,
    pub sources: Vec<PathBuf>,
    #[serde(skip)]
    primary_source: Option<PathBuf>,
    #[serde(skip)]
    dependencies: Vec<(Option<PathBuf>, DependencyState)>,
    #[serde(skip)]
    hash: Option<ContentHash>,
    #[serde(skip)]
    ambiguous: bool,
}

impl ChangedAsset {
    pub fn has_unique_identity(&self) -> bool {
        !self.ambiguous
    }
}

pub(in crate::editor::assets) struct SourceReview {
    pub plan: ChangedPlan,
    pub invalid_sources: Vec<(PathBuf, String)>,
}

pub(in crate::editor::assets) fn review_sources(index: &Index) -> SourceReview {
    let mut assets = BTreeMap::<AssetId, ChangedAsset>::new();
    let mut changed = BTreeSet::new();
    let mut inputs = BTreeMap::new();
    let mut invalid = BTreeMap::new();
    for (row, file) in index.files.iter().enumerate() {
        if file.source || !file.kind.is_cooked() {
            continue;
        }
        let Some(id) = &file.id else { continue };
        let mut sources = BTreeSet::new();
        let mut blocked = false;
        for dep in index.detail(row).filter(|dep| dep.source) {
            let Some(path) = dep.path else { continue };
            if dep.state == DependencyState::Changed {
                sources.insert(path);
            } else if dep.state == DependencyState::Invalid
                && let Some(error) = index
                    .find(&path)
                    .and_then(|row| index.files[row].error.as_ref())
            {
                blocked = true;
                invalid.entry(path).or_insert_with(|| error.clone());
            }
        }
        if blocked || sources.is_empty() {
            continue;
        }
        changed.extend(sources.iter().cloned());
        let dependencies = index
            .detail(row)
            .filter(|dep| dep.source)
            .map(|dep| {
                if let Some(file) = dep
                    .path
                    .as_deref()
                    .and_then(|path| index.find(path))
                    .map(|row| &index.files[row])
                    && let Some(hash) = file.hash
                {
                    inputs.insert(file.path.clone(), hash);
                }
                (dep.path, dep.state)
            })
            .collect();
        match assets.entry(id.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(ChangedAsset {
                    id: id.clone(),
                    path: file.path.clone(),
                    sources: sources.into_iter().collect(),
                    primary_source: index.primary_source(row).map(Path::to_owned),
                    dependencies,
                    hash: file.hash,
                    ambiguous: index.identity_error(row).is_some(),
                });
            }
            Entry::Occupied(mut entry) => {
                let asset = entry.get_mut();
                asset.ambiguous = true;
                asset.sources.extend(sources);
                asset.sources.sort_unstable();
                asset.sources.dedup();
            }
        }
    }
    SourceReview {
        plan: ChangedPlan {
            assets: assets.into_values().collect(),
            source_count: changed.len(),
            inputs,
        },
        invalid_sources: invalid.into_iter().collect(),
    }
}

pub(in crate::editor::assets) fn stage_changed(
    root: &Path,
    cached: &Index,
    expected: ChangedPlan,
    cooker: Option<PathBuf>,
    progress: &JobProgress,
) -> Result<StagedReimport> {
    ensure!(!expected.is_empty(), "No cooked assets need reimport");
    validate_cooker(cooker.as_deref())?;
    let root = project_root(root)?;
    // Invalidate both managed directories even if file timestamps were preserved.
    let index = index::scan(&root, cached, &Changes::source(Path::new("")), progress)?;
    let current = review_sources(&index).plan;
    ensure!(
        current == expected,
        "Changed source dependents have changed since review. Refresh the review and retry."
    );
    let mut candidates = Vec::with_capacity(current.assets.len());
    let mut sources = BTreeSet::new();
    for asset in current.assets {
        ensure!(!asset.ambiguous, "Ambiguous cooked asset {}", asset.id);
        let row = index
            .find(&asset.path)
            .context("Reviewed cooked asset is missing")?;
        sources.extend(asset.sources);
        candidates.push(AffectedAsset {
            id: asset.id,
            path: asset.path,
            primary_source: asset.primary_source,
            state: DependencyState::Changed,
            row,
        });
    }
    check_legacy_consumers(&index, &candidates, &sources)?;
    let inputs = current
        .inputs
        .into_iter()
        .map(|(path, hash)| (root.join(path), hash))
        .collect();
    stage_candidates(
        root,
        &index,
        candidates,
        inputs,
        cooker,
        ReimportSources::Batch(sources.into_iter().collect()),
        progress,
    )
}

fn check_legacy_consumers(
    index: &Index,
    candidates: &[AffectedAsset],
    sources: &BTreeSet<PathBuf>,
) -> Result<()> {
    let planned = candidates
        .iter()
        .map(|item| item.row)
        .collect::<BTreeSet<_>>();
    for (row, file) in index.files.iter().enumerate() {
        if planned.contains(&row)
            || !matches!(file.kind, BrowserKind::Mesh | BrowserKind::Animation)
            || !file.dependencies.iter().any(|dep| {
                dep.kind == DependencyKind::Source
                    && dep
                        .id
                        .as_str()
                        .rsplit_once('/')
                        .is_some_and(|(_, suffix)| GltfInput::from_suffix(suffix).is_some())
            })
        {
            continue;
        }
        let uncertain = |path: &PathBuf| index.uncertain_legacy_consumer(row, path);
        let conflict = if let Some(parent) = index.primary_source(row).and_then(Path::parent) {
            sources
                .range(parent.to_owned()..)
                .take_while(|path| path.starts_with(parent))
                .any(uncertain)
        } else {
            sources.iter().any(uncertain)
        };
        ensure!(
            !conflict,
            "Cannot verify older source dependencies for {}. Reimport its glTF document first.",
            file.path.display()
        );
    }
    Ok(())
}
