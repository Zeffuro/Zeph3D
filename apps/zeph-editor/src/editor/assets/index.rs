mod dependency_details;
#[cfg(test)]
mod scale;

pub(super) use dependency_details::{DependencyDetail, DependencyRow, DependencyState};

use std::{
    collections::HashMap,
    fs::{self, File, Metadata},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{
    Asset, AssetId, ContentHash, Dependency, DependencyKind, FontAsset, FontMetadata,
    RuntimeAssetDir, Texture, is_shared_gltf_texture_id, read_file,
};
use zeph_render::script_properties::ScriptAssetKind;

use super::{
    AssetBrowser, BrowserKind,
    jobs::{JobProgress, project_root},
    source,
    watch::Changes,
};

pub(super) const AREAS: [(&str, bool); 2] = [("assets", false), ("source", true)];
const MAX_FILES: usize = 100_000;
const MAX_VISITED: usize = 250_000;
const MAX_DEPTH: usize = 32;
const MAX_PATH: usize = 1024;
const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;
const MAX_GLOBAL_ISSUES: usize = 24;
const MAX_DIAGNOSTIC_BYTES: usize = 512;

#[derive(Default)]
pub(super) struct Index {
    pub files: Vec<Arc<IndexedFile>>,
    pub meshes: Arc<[AssetId]>,
    pub animations: Arc<[AssetId]>,
    reference_meshes: Arc<[AssetId]>,
    reference_animations: Arc<[AssetId]>,
    pub scripts: Arc<[AssetId]>,
    pub plugins: Arc<[AssetId]>,
    pub shaders: Arc<[AssetId]>,
    pub environments: Arc<[AssetId]>,
    pub textures: Arc<[AssetId]>,
    pub decal_textures: Arc<[AssetId]>,
    pub decal_data_textures: Arc<[AssetId]>,
    pub fonts: Arc<[AssetId]>,
    audio: Arc<[AssetId]>,
    pub problems: Vec<usize>,
    pub diagnostics: Vec<String>,
    pub skipped_diagnostics: usize,
    pub reused: usize,
    pub retained_bytes_estimate: usize,
    by_path: HashMap<PathBuf, usize>,
    #[cfg(windows)]
    case_aliases: HashMap<PathBuf, PathBuf>,
    cooked: HashMap<AssetId, Match>,
    runtime: Option<RuntimeAssetDir>,
    identity_errors: Vec<Option<&'static str>>,
    source_hashes: HashMap<ContentHash, Option<usize>>,
    source_stems: HashMap<BrowserKind, HashMap<String, Option<usize>>>,
}

impl AssetBrowser {
    pub fn script_reference_assets(&self, kind: ScriptAssetKind) -> &Arc<[AssetId]> {
        match kind {
            ScriptAssetKind::Mesh => &self.index.reference_meshes,
            ScriptAssetKind::Texture => &self.index.textures,
            ScriptAssetKind::Animation => &self.index.reference_animations,
            ScriptAssetKind::Environment => &self.index.environments,
            ScriptAssetKind::Font => &self.index.fonts,
            ScriptAssetKind::Audio => &self.index.audio,
        }
    }
}

impl From<ScriptAssetKind> for BrowserKind {
    fn from(kind: ScriptAssetKind) -> Self {
        match kind {
            ScriptAssetKind::Mesh => Self::Mesh,
            ScriptAssetKind::Texture => Self::Texture,
            ScriptAssetKind::Animation => Self::Animation,
            ScriptAssetKind::Environment => Self::Environment,
            ScriptAssetKind::Font => Self::Font,
            ScriptAssetKind::Audio => Self::Audio,
        }
    }
}

pub(super) struct IndexedFile {
    pub path: PathBuf,
    pub id: Option<AssetId>,
    pub kind: BrowserKind,
    pub source: bool,
    pub hash: Option<ContentHash>,
    pub dependencies: Vec<Dependency>,
    pub font_metadata: Option<Box<FontMetadata>>,
    pub error: Option<String>,
    pub searchable: String,
    pub stamp: Stamp,
    decal_texture_srgb: Option<bool>,
    gltf_paths: Vec<(source::GltfInput, PathBuf)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    change_time: (i64, i64, u64),
    #[cfg(windows)]
    creation_time: u64,
}

impl Stamp {
    pub fn new(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        Self {
            length: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            change_time: (metadata.ctime(), metadata.ctime_nsec(), metadata.ino()),
            #[cfg(windows)]
            creation_time: metadata.creation_time(),
        }
    }

    fn matches(self, other: Self) -> bool {
        self.modified.is_some() && self == other
    }
}

impl Index {
    pub fn find(&self, path: &Path) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    pub fn identity_error(&self, row: usize) -> Option<&'static str> {
        self.identity_errors[row]
    }

    pub fn cooked_row(&self, id: &AssetId) -> Option<usize> {
        let expected = Path::new("assets").join(id.relative_path());
        match self.locate_cooked(id, &expected) {
            Match::Found(row)
                if self.files[row].id.as_ref() == Some(id)
                    && self.files[row].kind.is_cooked()
                    && self.files[row].error.is_none() =>
            {
                Some(row)
            }
            _ => None,
        }
    }

    pub fn move_row(&self, id: &AssetId, cooked: bool) -> Option<usize> {
        if cooked {
            return self.cooked_row(id);
        }
        let relative = self.runtime.as_ref()?.relative_path(id).ok()?;
        let row = self.find(&Path::new("assets").join(relative.as_ref()))?;
        let file = &self.files[row];
        (file.id.as_ref() == Some(id) && file.error.is_none()).then_some(row)
    }

    pub fn movable(&self, row: usize) -> bool {
        let file = &self.files[row];
        file.id
            .as_ref()
            .is_some_and(|id| self.move_row(id, file.kind.is_cooked()) == Some(row))
    }

    fn locate_cooked(&self, id: &AssetId, canonical: &Path) -> Match {
        let row = self.find(canonical);
        #[cfg(windows)]
        let row = row.or_else(|| {
            self.case_aliases
                .get(canonical)
                .and_then(|path| self.find(path))
        });
        row.map(Match::Found)
            .or_else(|| self.cooked.get(id).copied())
            .unwrap_or(Match::Missing)
    }

    pub fn detail(&self, index: usize) -> impl Iterator<Item = DependencyDetail<'_>> {
        let file = &self.files[index];
        self.resolved_details(file, self.primary(file))
            .map(|(detail, _)| detail)
    }

    pub fn cooked_dependency(
        &self,
        number: usize,
        id: &AssetId,
    ) -> Option<(DependencyState, Option<usize>)> {
        let file = &self.files[number];
        let dependency = file
            .dependencies
            .iter()
            .find(|dependency| dependency.kind == DependencyKind::Asset && &dependency.id == id)?;
        let (target, _, state) = self.resolve(file, dependency, None);
        Some((state, target))
    }

    pub fn dependency_rows(&self, index: usize) -> impl Iterator<Item = DependencyRow<'_>> {
        let file = &self.files[index];
        self.explain_dependencies(file)
    }

    pub fn primary_source(&self, index: usize) -> Option<&Path> {
        match self.primary(&self.files[index])?.1 {
            Match::Found(row) => Some(&self.files[row].path),
            Match::Missing | Match::Ambiguous => None,
        }
    }

    pub fn uncertain_legacy_consumer(&self, row: usize, source: &Path) -> bool {
        let file = &self.files[row];
        let Some((index, primary)) = self.primary(file) else {
            return false;
        };
        let dependency = &file.dependencies[index];
        let recorded;
        let document = match primary {
            Match::Found(row)
                if self.files[row].error.is_none()
                    && self.files[row].hash == Some(dependency.hash) =>
            {
                return false;
            }
            Match::Found(row) => &self.files[row].path,
            Match::Missing | Match::Ambiguous => {
                recorded = source::decode_primary_path(&dependency.id);
                let Some(path) = recorded.as_deref() else {
                    return false;
                };
                path
            }
        };
        source::is_gltf(document)
            && document != source
            && document
                .parent()
                .is_some_and(|parent| source.starts_with(parent))
            && file.dependencies.iter().any(|dependency| {
                dependency.kind == DependencyKind::Source
                    && legacy_gltf_input(file, dependency).is_some()
            })
    }

    fn primary(&self, file: &IndexedFile) -> Option<(usize, Match)> {
        if file.is_bundled_atlas() {
            return None;
        }
        let legacy = source::legacy_id(file.id.as_ref()?, false);
        file.dependencies
            .iter()
            .enumerate()
            .find_map(|(index, dep)| {
                if dep.kind != DependencyKind::Source {
                    return None;
                }
                if let Some(path) = source::decode_primary_path(&dep.id) {
                    let located = self
                        .find(&path)
                        .map_or_else(|| self.source_hash_match(&dep.hash), Match::Found);
                    Some((index, located))
                } else {
                    let is_document =
                        matches!(file.kind, BrowserKind::Mesh | BrowserKind::Animation)
                            && dep.id.as_str().strip_suffix("/document") == Some(legacy.as_str());
                    let is_plain = file.kind != BrowserKind::Mesh && dep.id.as_str() == legacy;
                    if !is_document && !is_plain {
                        return None;
                    }
                    let stem = file.id.as_ref()?.as_str().rsplit('/').next()?;
                    let source_kind = if is_document {
                        BrowserKind::Mesh
                    } else {
                        file.kind
                    };
                    let matching_stem = self
                        .source_stems
                        .get(&source_kind)
                        .and_then(|map| map.get(stem));
                    let located = match matching_stem {
                        Some(Some(row)) => Match::Found(*row),
                        _ => self.source_hash_match(&dep.hash),
                    };
                    Some((index, located))
                }
            })
    }

    fn source_hash_match(&self, hash: &ContentHash) -> Match {
        match self.source_hashes.get(hash) {
            Some(Some(row)) => Match::Found(*row),
            Some(None) => Match::Ambiguous,
            None => Match::Missing,
        }
    }

    fn resolve(
        &self,
        file: &IndexedFile,
        dependency: &Dependency,
        primary: Option<(usize, Match)>,
    ) -> (Option<usize>, Option<PathBuf>, DependencyState) {
        let mut path = None;
        let found = if dependency.kind == DependencyKind::Asset {
            let expected = Path::new("assets").join(dependency.id.relative_path());
            let found = self.locate_cooked(&dependency.id, &expected);
            if matches!(found, Match::Missing) {
                path = Some(expected);
            }
            found
        } else if let Some(recorded) = source::decode_path(&dependency.id) {
            let found = self
                .find(&recorded)
                .map_or_else(|| self.source_hash_match(&dependency.hash), Match::Found);
            if !matches!(found, Match::Found(_)) {
                path = Some(recorded);
            }
            found
        } else if let Some((_, located)) =
            primary.filter(|(index, _)| std::ptr::eq(&file.dependencies[*index], dependency))
        {
            if !matches!(located, Match::Found(_)) {
                path = source::decode_path(&dependency.id);
            }
            located
        } else if let Some(input) = legacy_gltf_input(file, dependency) {
            path = primary.and_then(|(_, located)| match located {
                Match::Found(row) => self.files[row]
                    .gltf_paths
                    .iter()
                    .find(|(kind, _)| *kind == input)
                    .map(|(_, path)| path.clone()),
                _ => None,
            });
            path.as_deref()
                .and_then(|path| self.find(path))
                .map_or(Match::Missing, Match::Found)
        } else {
            self.source_hash_match(&dependency.hash)
        };
        match found {
            Match::Found(row) => {
                let target = &self.files[row];
                let state = if dependency.kind == DependencyKind::Asset
                    && (target.id.as_ref() != Some(&dependency.id) || !target.kind.is_cooked())
                {
                    DependencyState::Invalid
                } else {
                    match (target.error.as_ref(), target.hash) {
                        (Some(_), _) | (_, None) => DependencyState::Invalid,
                        (None, Some(hash)) if hash == dependency.hash => DependencyState::Current,
                        _ => DependencyState::Changed,
                    }
                };
                (Some(row), path, state)
            }
            Match::Missing => (None, path, DependencyState::Missing),
            Match::Ambiguous => (None, path, DependencyState::Ambiguous),
        }
    }

    fn issue(&mut self, message: impl Into<String>) {
        if self.diagnostics.len() < MAX_GLOBAL_ISSUES {
            self.diagnostics.push(bounded_diagnostic(message.into()));
        } else {
            self.skipped_diagnostics += 1;
        }
    }

    fn open_directory(&mut self, path: &Path) -> Option<fs::ReadDir> {
        match fs::read_dir(path) {
            Ok(entries) => Some(entries),
            Err(error) => {
                self.issue(format!("Read {}: {error}", path.display()));
                None
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Match {
    Found(usize),
    Missing,
    Ambiguous,
}

fn legacy_gltf_input(file: &IndexedFile, dependency: &Dependency) -> Option<source::GltfInput> {
    if !matches!(file.kind, BrowserKind::Mesh | BrowserKind::Animation) {
        return None;
    }
    let legacy = source::legacy_id(file.id.as_ref()?, true);
    source::GltfInput::from_suffix(
        dependency
            .id
            .as_str()
            .strip_prefix(legacy.strip_suffix("document")?)?,
    )
}

pub(super) fn scan(
    root: &Path,
    previous: &Index,
    changes: &Changes,
    progress: &JobProgress,
) -> Result<Index> {
    let root = project_root(root)?;
    let mut index = Index::default();
    match RuntimeAssetDir::open(&root.join("assets")) {
        Ok(runtime) => index.runtime = Some(runtime),
        Err(error) => index.issue(format!("Runtime asset locations: {error:#}")),
    }
    let runtime_unchanged = index.runtime == previous.runtime;
    let mut visited = 0;
    let mut budget = 0;
    'areas: for (area, source_area) in AREAS {
        let path = root.join(area);
        match path.symlink_metadata() {
            Ok(metadata)
                if metadata.is_dir() && path.canonicalize().ok().as_ref() == Some(&path) => {}
            Ok(_) => {
                index.issue(format!("{area}/ is not an ordinary project directory"));
                continue;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                index.issue(format!("Open {area}/: {error}"));
                continue;
            }
        }
        let Some(entries) = index.open_directory(&path) else {
            continue;
        };
        let mut pending = vec![(path, entries)];
        while let Some((directory, entries)) = pending.last_mut() {
            let Some(entry) = entries.next() else {
                pending.pop();
                continue;
            };
            progress.check()?;
            if visited >= MAX_VISITED || index.files.len() >= MAX_FILES || budget >= MAX_INDEX_BYTES
            {
                index.issue("Scan limit reached. Some project files were omitted.");
                break 'areas;
            }
            visited += 1;
            progress.advance();
            let result = entry.and_then(|entry| Ok((entry.path(), entry.file_type()?)));
            let (absolute, file_type) = match result {
                Ok(value) => value,
                Err(error) => {
                    index.issue(format!("Read entry in {}: {error}", directory.display()));
                    continue;
                }
            };
            let path = absolute
                .strip_prefix(&root)
                .expect("directory under project root");
            if path.to_str().is_none_or(|path| path.len() > MAX_PATH) {
                index.issue(format!("Skipped unsupported path {}", path.display()));
                continue;
            }
            if file_type.is_dir()
                && pending.len() < MAX_DEPTH
                && absolute.canonicalize().ok().as_ref() == Some(&absolute)
            {
                if let Some(entries) = index.open_directory(&absolute) {
                    pending.push((absolute, entries));
                }
            } else if file_type.is_file() {
                let extension = source::extension(path);
                let relative = (!source_area
                    && matches!(
                        extension.as_str(),
                        "wav" | "luau" | "wasm" | "json" | "wgsl"
                    ))
                .then(|| {
                    path.strip_prefix("assets")
                        .expect("runtime asset directory")
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/")
                });
                let registered = relative
                    .as_deref()
                    .and_then(|path| index.runtime.as_ref()?.registered_id(path));
                let kind = if registered.is_some() && extension == "json" {
                    Some(BrowserKind::RuntimeUi)
                } else if registered.is_some() && extension == "wgsl" {
                    Some(BrowserKind::Shader)
                } else {
                    classify(path, &extension, source_area)
                };
                let Some(kind) = kind else {
                    continue;
                };
                let metadata = match absolute.metadata() {
                    Ok(metadata) if metadata.is_file() => metadata,
                    Ok(_) => continue,
                    Err(error) => {
                        index.issue(format!("Inspect {}: {error}", path.display()));
                        continue;
                    }
                };
                let stamp = Stamp::new(&metadata);
                let file = if let Some(existing) = previous
                    .find(path)
                    .map(|row| &previous.files[row])
                    .filter(|file| {
                        file.error.is_none()
                            && stamp.matches(file.stamp)
                            && !changes.invalidates(path)
                            && (relative.is_none() || runtime_unchanged)
                    }) {
                    index.reused += 1;
                    existing.clone()
                } else {
                    let identity = relative.as_deref().map(|relative| {
                        runtime_identity(index.runtime.as_ref(), path, relative, kind, registered)
                    });
                    let mut file = IndexedFile {
                        path: path.into(),
                        kind,
                        source: source_area,
                        stamp,
                        id: None,
                        hash: None,
                        dependencies: Vec::new(),
                        font_metadata: None,
                        gltf_paths: Vec::new(),
                        decal_texture_srgb: None,
                        error: None,
                        searchable: String::new(),
                    };
                    read_indexed(&mut file, &absolute, &extension, identity, progress);
                    progress.check()?;
                    Arc::new(file)
                };
                budget += retained_estimate(&file);
                if budget > MAX_INDEX_BYTES {
                    index.issue("Scan memory limit reached. Some project files were omitted.");
                    break 'areas;
                }
                #[cfg(windows)]
                if !source_area
                    && extension == "zasset"
                    && let Some(alias) = canonical_case_alias(&root, path, &absolute)
                {
                    index.case_aliases.insert(alias, path.to_owned());
                }
                index.files.push(file);
            } else {
                index.issue(format!(
                    "Skipped linked or excessively nested path {}",
                    path.display()
                ));
            }
        }
    }
    index.retained_bytes_estimate = budget.min(MAX_INDEX_BYTES);
    index.finalize(progress)?;
    Ok(index)
}

#[cfg(windows)]
fn canonical_case_alias(root: &Path, path: &Path, absolute: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    if !text.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return None;
    }
    let alias = PathBuf::from(text.to_ascii_lowercase());
    (root.join(&alias).canonicalize().ok().as_deref() == Some(absolute)).then_some(alias)
}

impl Index {
    fn finalize(&mut self, progress: &JobProgress) -> Result<()> {
        self.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        for (row, file) in self.files.iter().enumerate() {
            progress.check()?;
            self.by_path.insert(file.path.clone(), row);
            if file.source {
                if let Some(hash) = file.hash {
                    unique_entry(&mut self.source_hashes, hash, row);
                }
                if let Some(stem) = file.path.file_stem().and_then(|stem| stem.to_str()) {
                    unique_entry(
                        self.source_stems.entry(file.kind).or_default(),
                        stem.to_owned(),
                        row,
                    );
                }
            } else if let Some(id) = &file.id
                && (file.kind.is_cooked() || file.kind == BrowserKind::Cooked)
            {
                self.cooked
                    .entry(id.clone())
                    .and_modify(|previous| *previous = Match::Ambiguous)
                    .or_insert(Match::Found(row));
            }
        }
        let mut meshes = Vec::new();
        let mut animations = Vec::new();
        let mut scripts = Vec::new();
        let mut plugins = Vec::new();
        let mut shaders = Vec::new();
        let mut environments = Vec::new();
        let mut textures = Vec::new();
        let mut decal_textures = Vec::new();
        let mut decal_data_textures = Vec::new();
        let mut fonts = Vec::new();
        let mut audio = Vec::new();
        for (row, file) in self.files.iter().enumerate() {
            progress.check()?;
            if !file.source
                && file.error.is_none()
                && let Some(id) = &file.id
            {
                match file.kind {
                    BrowserKind::Script => scripts.push(id.clone()),
                    BrowserKind::Plugin => plugins.push(id.clone()),
                    BrowserKind::Shader => shaders.push(id.clone()),
                    BrowserKind::Audio
                        if ScriptAssetKind::of(id) == Some(ScriptAssetKind::Audio) =>
                    {
                        audio.push(id.clone());
                    }
                    _ => {}
                }
            }
            let issue = file.id.as_ref().and_then(|id| {
                if file.source || !file.kind.is_cooked() || file.error.is_some() {
                    return None;
                }
                let canonical = Path::new("assets").join(id.relative_path());
                match self.locate_cooked(id, &canonical) {
                    Match::Found(selected) if row == selected => {
                        if file.kind == BrowserKind::Mesh {
                            meshes.push(id.clone());
                        }
                        if file.kind == BrowserKind::Animation {
                            animations.push(id.clone());
                        }
                        if file.kind == BrowserKind::Environment && id.as_str().starts_with("environment/") {
                            environments.push(id.clone());
                        }
                        if file.kind == BrowserKind::Texture && id.as_str().starts_with("texture/") {
                            textures.push(id.clone());
                            match file.decal_texture_srgb {
                                Some(true) => decal_textures.push(id.clone()),
                                Some(false) => decal_data_textures.push(id.clone()),
                                None => {}
                            }
                        }
                        if file.kind == BrowserKind::Font && id.as_str().starts_with("font/") {
                            fonts.push(id.clone());
                        }
                        None
                    }
                    Match::Found(_) => Some("The canonical asset path takes precedence for this ID."),
                    Match::Ambiguous => Some("Multiple relocated files declare this ID. Keep one at the canonical path or remove the extra copies."),
                    Match::Missing => unreachable!("Indexed cooked asset has a location"),
                }
            });
            self.identity_errors.push(issue);
            let count = self
                .detail(row)
                .filter(|dep| dep.state.needs_attention())
                .count();
            self.problems
                .push(count + usize::from(file.error.is_some() || issue.is_some()));
        }
        meshes.sort_unstable();
        self.meshes = meshes.into();
        self.reference_meshes = reference_catalog(&self.meshes, ScriptAssetKind::Mesh);
        animations.sort_unstable();
        self.animations = animations.into();
        self.reference_animations = reference_catalog(&self.animations, ScriptAssetKind::Animation);
        scripts.sort_unstable();
        self.scripts = scripts.into();
        plugins.sort_unstable();
        self.plugins = plugins.into();
        shaders.sort_unstable();
        self.shaders = shaders.into();
        environments.sort_unstable();
        self.environments = environments.into();
        textures.sort_unstable();
        self.textures = textures.into();
        decal_textures.sort_unstable();
        self.decal_textures = decal_textures.into();
        decal_data_textures.sort_unstable();
        self.decal_data_textures = decal_data_textures.into();
        fonts.sort_unstable();
        self.fonts = fonts.into();
        audio.sort_unstable();
        self.audio = audio.into();
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn scale_fixture(count: usize) -> Result<Self> {
        scale::fixture(count)
    }
}

impl IndexedFile {
    fn is_bundled_atlas(&self) -> bool {
        super::runtime_ui_font::is_bundled_atlas(self.id.as_ref(), self.hash)
    }
}

fn reference_catalog(catalog: &Arc<[AssetId]>, kind: ScriptAssetKind) -> Arc<[AssetId]> {
    let eligible = |id: &AssetId| ScriptAssetKind::of(id) == Some(kind);
    if catalog.iter().all(eligible) {
        Arc::clone(catalog)
    } else {
        catalog.iter().filter(|id| eligible(id)).cloned().collect()
    }
}

fn classify(path: &Path, extension: &str, source: bool) -> Option<BrowserKind> {
    Some(match (source, extension) {
        (false, "zasset") => BrowserKind::Cooked,
        (false, "wav") => BrowserKind::Audio,
        (false, "luau") => BrowserKind::Script,
        (false, "wasm") => BrowserKind::Plugin,
        (false, "json") if path.starts_with("assets/ui") => BrowserKind::RuntimeUi,
        (false, "wgsl") if path.starts_with("assets/shader") => BrowserKind::Shader,
        (true, "wav") => BrowserKind::Audio,
        (true, "luau") => BrowserKind::Script,
        (true, "wasm" | "wat") => BrowserKind::Plugin,
        (true, _) => {
            BrowserKind::import_kind_for_extension(extension).unwrap_or(BrowserKind::Source)
        }
        _ => return None,
    })
}

fn read_indexed(
    file: &mut IndexedFile,
    absolute: &Path,
    extension: &str,
    identity: Option<Result<AssetId>>,
    progress: &JobProgress,
) {
    let result = (|| {
        if file.source {
            if matches!(extension, "gltf" | "glb") {
                let bytes = read_file(absolute)?;
                file.hash = Some(zeph_asset::content_hash(&bytes));
                file.gltf_paths = source::gltf_paths(&file.path, &bytes)?;
            } else {
                file.hash = Some(source::fingerprint(absolute, progress)?);
            }
        } else if file.kind == BrowserKind::Cooked {
            let bytes = read_file(absolute)?;
            let asset = match Asset::decode(&bytes) {
                Ok(asset) => asset,
                Err(error) => {
                    file.id = Asset::read_id(bytes.as_slice(), bytes.len() as u64).ok();
                    return Err(error);
                }
            };
            file.id = Some(asset.id.clone());
            file.kind = asset.kind.into();
            file.hash = Some(asset.hash);
            if file.kind == BrowserKind::Texture
                && asset.id.as_str().starts_with("texture/")
                && !is_shared_gltf_texture_id(&asset.id)
            {
                file.decal_texture_srgb = Texture::asset_srgb(&asset).ok();
            } else if file.kind == BrowserKind::Font {
                file.font_metadata = FontAsset::source_bytes(&asset)
                    .ok()
                    .and_then(FontMetadata::from_bytes)
                    .map(Box::new);
            }
            file.dependencies = asset.dependencies;
        } else {
            file.id = Some(identity.expect("runtime identity")?);
            if file.kind == BrowserKind::RuntimeUi {
                let asset = File::open(absolute)?;
                let mut bytes = Vec::new();
                asset
                    .take(zeph_ui::MAX_DOCUMENT_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)?;
                let document = zeph_ui::Document::from_json(&bytes)?;
                zeph_ui::menu::Menu::validate_document(&document)?;
                file.hash = Some(zeph_asset::content_hash(&bytes));
            }
        }
        let current = Stamp::new(&absolute.metadata()?);
        ensure!(
            current == file.stamp,
            "File changed while indexing. Refresh the browser."
        );
        Ok(())
    })();
    if let Err(error) = result {
        file.font_metadata = None;
        file.error = Some(bounded_diagnostic(format!("{error:#}")));
    }
    file.searchable = searchable(&file.path, file.id.as_ref());
}

fn runtime_identity(
    directory: Option<&RuntimeAssetDir>,
    path: &Path,
    relative: &str,
    kind: BrowserKind,
    registered: Option<&AssetId>,
) -> Result<AssetId> {
    let directory = directory.context("The runtime asset location table could not be read")?;
    let id = match registered {
        Some(id) => id.clone(),
        None => plain_id(path, kind)?,
    };
    ensure!(
        directory.relative_path(&id)? == relative,
        "Runtime asset {id} uses a different path"
    );
    Ok(id)
}

fn searchable(path: &Path, id: Option<&AssetId>) -> String {
    let mut value = path.to_string_lossy().replace('\\', "/").to_lowercase();
    if let Some(id) = id {
        value.push('\n');
        value.push_str(id.as_str());
    }
    value
}

fn plain_id(path: &Path, kind: BrowserKind) -> Result<AssetId> {
    let relative = path.strip_prefix("assets")?.with_extension("");
    let name = relative
        .iter()
        .map(|component| component.to_str().context("Non-UTF-8 asset path"))
        .collect::<Result<Vec<_>>>()?
        .join("/");
    let id = AssetId::parse(name)?;
    let expected = match kind {
        BrowserKind::Audio => id.audio_relative_path()?,
        BrowserKind::Script => id.script_relative_path()?,
        BrowserKind::Plugin => id.plugin_relative_path()?,
        BrowserKind::RuntimeUi => zeph_render::runtime_ui_relative_path(&id)?,
        BrowserKind::Shader => zeph_asset::runtime_relative_path(&id)?,
        _ => unreachable!("uncooked asset"),
    };
    ensure!(
        path == Path::new("assets").join(&expected),
        "Expected path assets/{}",
        expected.display()
    );
    Ok(id)
}

fn bounded_diagnostic(mut message: String) -> String {
    if message.len() > MAX_DIAGNOSTIC_BYTES {
        message.truncate(message.floor_char_boundary(MAX_DIAGNOSTIC_BYTES));
    }
    message
}

fn unique_entry<K: Eq + std::hash::Hash>(
    entries: &mut HashMap<K, Option<usize>>,
    key: K,
    row: usize,
) {
    entries
        .entry(key)
        .and_modify(|slot| *slot = None)
        .or_insert(Some(row));
}

fn retained_estimate(file: &IndexedFile) -> usize {
    544 + size_of::<Option<Box<FontMetadata>>>()
        + file.path.as_os_str().len() * 2
        + file.searchable.len()
        + file.id.as_ref().map_or(0, |id| {
            let bytes = id.as_str().len() * 2;
            if matches!(
                file.kind,
                BrowserKind::Mesh
                    | BrowserKind::Animation
                    | BrowserKind::Script
                    | BrowserKind::Audio
            ) || file.decal_texture_srgb.is_some()
            {
                bytes + size_of::<AssetId>() + id.as_str().len()
            } else {
                bytes
            }
        })
        + file.error.as_ref().map_or(0, String::len)
        + file.font_metadata.as_ref().map_or(0, |font| {
            size_of::<FontMetadata>()
                + [
                    &font.family,
                    &font.copyright,
                    &font.license,
                    &font.license_url,
                ]
                .into_iter()
                .flatten()
                .map(String::capacity)
                .sum::<usize>()
        })
        + file
            .dependencies
            .iter()
            .map(|dep| size_of::<Dependency>() + dep.id.as_str().len())
            .sum::<usize>()
        + file
            .gltf_paths
            .iter()
            .map(|(_, path)| size_of::<(source::GltfInput, PathBuf)>() + path.as_os_str().len())
            .sum::<usize>()
}
