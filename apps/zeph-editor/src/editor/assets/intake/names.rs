use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{Asset, AssetId, ContentHash, CookedAssetDir, DependencyKind, read_file};

use super::{Plan, import, missing_drop_source, source};
use crate::editor::assets::{
    index::Stamp,
    jobs::{JobProgress, check_regular},
};

pub(super) enum Destination {
    Import(AssetId, PathBuf),
    Reuse(ReusedAsset),
}

pub(super) struct ReusedAsset {
    id: AssetId,
    relative: PathBuf,
    stamp: Stamp,
}

impl ReusedAsset {
    pub(super) fn accept(self, root: &Path) -> Result<(AssetId, PathBuf)> {
        let path = root.join(&self.relative);
        check_regular(&path)?;
        let canonical = Path::new("assets").join(self.id.relative_path());
        let path_is_current = self.relative == canonical
            || !exists(&root.join(&canonical))?
            || CookedAssetDir::open(&root.join("assets"))?
                .find(&self.id)?
                .as_ref()
                == Some(&path);
        ensure!(
            path_is_current && Stamp::new(&path.metadata()?) == self.stamp,
            "{} changed during import. Drop the file again.",
            self.id
        );
        Ok((self.id, self.relative))
    }
}

pub(super) struct Names<'a> {
    root: &'a Path,
    cooked: CookedAssetDir,
    reserved: HashSet<AssetId>,
}

impl<'a> Names<'a> {
    pub(super) fn new(root: &'a Path) -> Result<Self> {
        Ok(Self {
            root,
            cooked: CookedAssetDir::open(&root.join("assets"))?,
            reserved: HashSet::new(),
        })
    }

    pub(super) fn choose(
        &self,
        plan: &Plan,
        fingerprint_bytes: &mut usize,
        progress: &JobProgress,
    ) -> Result<Destination> {
        let suggested = source::suggest_asset_id(&plan.path, plan.kind)?;
        let mut inputs = None;
        let mut occupied = self.occupied_names(&suggested, progress)?;
        for &number in &occupied {
            progress.check()?;
            let id = numbered(&suggested, number)?;
            let bundle = managed_bundle(&id);
            import::prepare_parent(self.root, &bundle, false)?;
            let Ok(Some(cooked)) = self.cooked.find(&id) else {
                continue;
            };
            let files = match &inputs {
                Some(files) => files,
                None => inputs.insert(plan.fingerprints(fingerprint_bytes, progress)?),
            };
            let Ok(metadata) = cooked.metadata() else {
                continue;
            };
            let stamp = Stamp::new(&metadata);
            if self.matches(&id, &cooked, &bundle, plan, files, progress)?
                && cooked
                    .metadata()
                    .is_ok_and(|metadata| Stamp::new(&metadata) == stamp)
            {
                let relative = cooked.strip_prefix(self.root)?.to_owned();
                return Ok(Destination::Reuse(ReusedAsset {
                    id,
                    relative,
                    stamp,
                }));
            }
        }
        occupied.extend(
            self.reserved
                .iter()
                .filter_map(|id| ordinal(suggested.as_str(), id.as_str())),
        );
        for number in 1.. {
            progress.check()?;
            if occupied.contains(&number) {
                continue;
            }
            let id = numbered(&suggested, number)?;
            let bundle = managed_bundle(&id);
            import::prepare_parent(self.root, &bundle, false)?;
            if !exists(&self.root.join(&bundle))?
                && !exists(&self.cooked.directory().join(id.relative_path()))?
            {
                return Ok(Destination::Import(id, bundle));
            }
        }
        unreachable!("a project has finitely many assets")
    }

    pub(super) fn reserve(&mut self, id: AssetId) {
        self.reserved.insert(id);
    }

    fn occupied_names(&self, id: &AssetId, progress: &JobProgress) -> Result<BTreeSet<u64>> {
        let (namespace, name) = id.as_str().split_once('/').expect("import namespace");
        let relative = Path::new("assets").join(id.relative_path());
        import::prepare_parent(self.root, &relative, false)?;
        let directory = self.cooked.directory().join(namespace);
        let mut numbers = BTreeSet::new();
        match fs::read_dir(&directory) {
            Ok(files) => {
                for file in files {
                    progress.check()?;
                    let path = file?.path();
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("zasset"))
                        && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
                    {
                        let lower;
                        let stem = if cfg!(windows) {
                            lower = stem.to_ascii_lowercase();
                            &lower
                        } else {
                            stem
                        };
                        numbers.extend(ordinal(name, stem));
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("scan {}", directory.display()));
            }
        }
        numbers.extend(
            self.cooked
                .relocated_ids()?
                .filter_map(|other| ordinal(id.as_str(), other.as_str())),
        );
        Ok(numbers)
    }

    fn matches(
        &self,
        id: &AssetId,
        cooked: &Path,
        bundle: &Path,
        plan: &Plan,
        inputs: &[(PathBuf, ContentHash)],
        progress: &JobProgress,
    ) -> Result<bool> {
        let Ok(bytes) = read_file(cooked) else {
            return Ok(false);
        };
        let Ok(asset) = Asset::decode(&bytes) else {
            return Ok(false);
        };
        let primary = source::portable_path(&bundle.join(&inputs[0].0))?;
        if &asset.id != id
            || plan
                .kind
                .import_namespace()
                .is_none_or(|(kind, _)| kind != asset.kind)
            || !asset.dependencies.iter().any(|dep| {
                dep.kind == DependencyKind::Source
                    && dep.hash == inputs[0].1
                    && source::decode_primary_path(&dep.id).as_ref() == Some(&primary)
            })
        {
            return Ok(false);
        }
        let mut recorded = HashSet::new();
        for dependency in &asset.dependencies {
            progress.check()?;
            match dependency.kind {
                DependencyKind::Source => {
                    let Some(path) = plan.recorded_input(&dependency.id, id, bundle) else {
                        return Ok(false);
                    };
                    if !inputs
                        .iter()
                        .any(|(input, hash)| *input == path && *hash == dependency.hash)
                    {
                        return Ok(false);
                    }
                    recorded.insert(path);
                }
                DependencyKind::Asset if self.cooked.load_shared_texture(dependency).is_err() => {
                    return Ok(false);
                }
                DependencyKind::Asset => {}
            }
        }
        for (input, hash) in inputs {
            progress.check()?;
            let relative = source::portable_path(&bundle.join(input))?;
            let path = self.root.join(&relative);
            if !exists(&path)? && recorded.contains(input) {
                continue;
            }
            if check_regular(&path).is_err()
                || source::fingerprint(&path, progress).ok().as_ref() != Some(hash)
            {
                progress.check()?;
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl Plan {
    fn recorded_input(
        &self,
        dependency: &AssetId,
        asset: &AssetId,
        bundle: &Path,
    ) -> Option<PathBuf> {
        if let Some(path) = source::decode_path(dependency) {
            return path.strip_prefix(bundle).ok().map(Path::to_owned);
        }
        let legacy = source::legacy_id(asset, false);
        let index = source::GltfInput::from_suffix(
            dependency.as_str().strip_prefix(&format!("{legacy}/"))?,
        )?;
        self.gltf_inputs
            .iter()
            .find_map(|(input, relative)| (*input == index).then(|| relative.clone()))
    }

    fn fingerprints(
        &self,
        remaining: &mut usize,
        progress: &JobProgress,
    ) -> Result<Vec<(PathBuf, ContentHash)>> {
        let filename = self.path.file_name().context("missing dropped file name")?;
        let primary =
            fingerprint_drop(&self.path, remaining, progress).map_err(missing_drop_source)?;
        ensure!(
            self.document_hash.is_none_or(|hash| hash == primary),
            "The glTF document changed while reading. Drop it again."
        );
        let mut inputs = vec![(PathBuf::from(filename), primary)];
        for (relative, external) in &self.dependencies {
            inputs.push((
                relative.clone(),
                fingerprint_drop(external, remaining, progress).map_err(missing_drop_source)?,
            ));
        }
        Ok(inputs)
    }
}

fn fingerprint_drop(
    path: &Path,
    remaining: &mut usize,
    progress: &JobProgress,
) -> Result<ContentHash> {
    check_regular(path)?;
    let metadata = path.metadata()?;
    *remaining = remaining
        .checked_sub(usize::try_from(metadata.len())?)
        .context("dropped sources exceed the comparison size limit")?;
    let hash = source::fingerprint(path, progress)?;
    ensure!(
        Stamp::new(&path.metadata()?) == Stamp::new(&metadata),
        "Source changed while reading. Drop it again."
    );
    Ok(hash)
}

fn managed_bundle(id: &AssetId) -> PathBuf {
    Path::new("source/imported").join(id.as_str())
}

fn numbered(id: &AssetId, number: u64) -> Result<AssetId> {
    if number == 1 {
        Ok(id.clone())
    } else {
        AssetId::parse(format!("{id}-{number}"))
    }
}

fn ordinal(base: &str, candidate: &str) -> Option<u64> {
    let suffix = candidate.strip_prefix(base)?;
    if suffix.is_empty() {
        return Some(1);
    }
    let suffix = suffix.strip_prefix('-')?;
    if suffix.starts_with('0') || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = suffix.parse().ok()?;
    (number >= 2).then_some(number)
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}
