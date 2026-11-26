use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{Asset, AssetId, ContentHash, CookedAssetDir, DependencyKind, Mesh, read_file};

use super::{
    BrowserKind, ImportRequest, import,
    index::{self, DependencyState, Index},
    jobs::{JobProgress, check_regular, project_root},
    source,
    watch::Changes,
};

mod tree;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::editor) struct ReimportRequest {
    pub source: PathBuf,
    #[serde(default)]
    pub cooker: Option<PathBuf>,
}

impl ReimportRequest {
    pub fn validate(&self) -> Result<()> {
        source::validate_source_path(&self.source)?;
        ensure!(
            self.cooker.as_ref().is_none_or(|path| path.is_absolute()),
            "The cooker executable path must be absolute"
        );
        Ok(())
    }
}

#[derive(Serialize)]
pub(super) struct AffectedAsset {
    id: AssetId,
    path: PathBuf,
    primary_source: Option<PathBuf>,
    state: DependencyState,
    #[serde(skip)]
    row: usize,
}

pub(super) fn plan(index: &Index, path: &Path) -> Vec<AffectedAsset> {
    let Some(source_row) = index.find(path) else {
        return Vec::new();
    };
    let mut assets = Vec::new();
    for (row, file) in index.files.iter().enumerate() {
        if file.source || !file.kind.is_cooked() {
            continue;
        }
        let Some(id) = &file.id else { continue };
        let state = index
            .detail(row)
            .find(|dependency| {
                dependency.source
                    && dependency.path.as_deref().and_then(|path| index.find(path))
                        == Some(source_row)
            })
            .map(|dependency| dependency.state);
        if let Some(state) = state {
            assets.push(AffectedAsset {
                id: id.clone(),
                path: file.path.clone(),
                primary_source: index.primary_source(row).map(Path::to_owned),
                state,
                row,
            });
        }
    }
    assets.sort_unstable_by(|a, b| a.id.cmp(&b.id).then(a.path.cmp(&b.path)));
    assets
}

pub(super) struct StagedReimport {
    root: PathBuf,
    tree: tree::StagedTree,
    inputs: BTreeMap<PathBuf, ContentHash>,
    original: BTreeMap<PathBuf, ContentHash>,
    report: ReimportReport,
}

#[derive(Serialize)]
pub(super) struct ReimportReport {
    pub source: PathBuf,
    pub assets: Vec<AssetId>,
    pub retained_backup: Option<PathBuf>,
}

impl StagedReimport {
    pub fn install(mut self) -> Result<ReimportReport> {
        let progress = JobProgress::default();
        for (path, expected) in &self.inputs {
            check_regular(path)?;
            ensure!(
                source::fingerprint(path, &progress)? == *expected,
                "Source {} changed during reimport. Retry.",
                path.display()
            );
        }
        for (path, hash) in &self.original {
            check_regular(path)?;
            ensure!(
                source::fingerprint(path, &progress)? == *hash,
                "Cooked asset {} changed during reimport. Retry.",
                path.display()
            );
        }
        self.report.retained_backup = self.tree.install(&self.root, &progress)?;
        Ok(self.report)
    }
}

pub(super) fn stage(
    root: &Path,
    cached: &Index,
    request: ReimportRequest,
    progress: &JobProgress,
) -> Result<StagedReimport> {
    request.validate()?;
    let root = project_root(root)?;
    let selected = root.join(&request.source);
    check_regular(&selected)?;
    let selected_hash = source::fingerprint(&selected, progress)?;
    let index = index::scan(&root, cached, &Changes::source(&request.source), progress)?;
    let source_row = index
        .find(&request.source)
        .context("Source is missing from the asset index")?;
    ensure!(
        index.files[source_row].hash == Some(selected_hash),
        "Source changed while finding dependents. Retry."
    );
    let candidates: Vec<_> = plan(&index, &request.source)
        .into_iter()
        .filter(|item| item.state == DependencyState::Changed)
        .collect();
    let planned: BTreeSet<_> = candidates.iter().map(|item| item.row).collect();
    for (row, file) in index.files.iter().enumerate() {
        if !planned.contains(&row)
            && index.uncertain_legacy_consumer(row, &index.files[source_row].path)
        {
            anyhow::bail!(
                "Cannot verify older source dependencies for {}. Reimport its glTF document first.",
                file.path.display()
            );
        }
    }
    ensure!(
        !candidates.is_empty(),
        "No cooked assets need reimport from this source"
    );
    let live_root = root.join("assets");
    let live = CookedAssetDir::open(&live_root)?;
    let mut replacements = BTreeSet::new();
    let mut original = BTreeMap::new();
    let mut inputs = BTreeMap::from([(selected, selected_hash)]);
    let mut staged = Vec::with_capacity(candidates.len());
    for item in candidates {
        progress.check()?;
        ensure!(
            index.identity_error(item.row).is_none(),
            "Ambiguous cooked asset {}",
            item.id
        );
        let path = live.require(&item.id)?;
        ensure!(
            path == root.join(&item.path),
            "Cooked asset {} moved. Retry.",
            item.id
        );
        let bytes = read_file(&path)?;
        let old = Asset::decode(&bytes)?;
        ensure!(
            old.id == item.id && Some(old.hash) == index.files[item.row].hash,
            "Cooked asset {} changed while preparing reimport",
            item.id
        );
        let kind = BrowserKind::from(old.kind);
        let primary = source::portable_path(
            &item
                .primary_source
                .context("Cooked asset has no unambiguous primary source")?,
        )?;
        let mesh_lods = kind == BrowserKind::Mesh && !Mesh::decode(&old)?.lods().is_empty();
        let new = import::cook(
            root.clone(),
            ImportRequest {
                kind,
                source: primary,
                id: item.id.clone(),
                cooker: request.cooker.clone(),
                mesh_lods,
            },
            progress,
        )
        .with_context(|| format!("recook {}", item.id))?;
        for (path, hash) in new.inputs() {
            ensure!(
                inputs
                    .insert(path.clone(), *hash)
                    .is_none_or(|old| old == *hash),
                "Source {} changed between cooks. Retry.",
                path.display()
            );
        }
        let relative = path.strip_prefix(&live_root)?.to_owned();
        ensure!(
            replacements.insert(relative.clone()),
            "Multiple reimports target the same asset"
        );
        original.insert(path, zeph_asset::content_hash(&bytes));
        staged.push((item.id, relative, new));
    }

    let tree = tree::StagedTree::build(&root, &replacements, progress)?;
    let staged_root = tree.assets();
    let directory = CookedAssetDir::open(&staged_root)?;
    let mut assets = BTreeMap::new();
    for (id, relative, cook) in staged {
        progress.check()?;
        let path = staged_root.join(relative);
        cook.stage_replacement(&directory, &path)?;
        let bytes = read_file(&path)?;
        assets.insert(id, Asset::decode(&bytes)?.hash);
    }
    let directory = CookedAssetDir::open(&staged_root)?;
    for file in &index.files {
        let Some(id) = file.id.as_ref().filter(|_| !file.source) else {
            continue;
        };
        if assets.contains_key(id) {
            let bytes = read_file(&directory.require(id)?)?;
            for dep in Asset::decode(&bytes)?
                .dependencies
                .into_iter()
                .filter(|dep| dep.kind == DependencyKind::Asset)
            {
                let bytes = read_file(&directory.require(&dep.id)?)?;
                let target = Asset::decode(&bytes)?;
                ensure!(
                    target.id == dep.id && target.hash == dep.hash,
                    "Recook of {id} has a stale dependency on {}",
                    dep.id
                );
            }
        } else {
            for dep in file
                .dependencies
                .iter()
                .filter(|dep| dep.kind == DependencyKind::Asset)
            {
                if let Some(hash) = assets.get(&dep.id) {
                    ensure!(
                        *hash == dep.hash,
                        "Reimport of {} would invalidate the cooked dependency pinned by {id}",
                        dep.id
                    );
                }
            }
        }
    }
    progress.check()?;
    Ok(StagedReimport {
        root,
        tree,
        inputs,
        original,
        report: ReimportReport {
            source: request.source,
            assets: assets.into_keys().collect(),
            retained_backup: None,
        },
    })
}
