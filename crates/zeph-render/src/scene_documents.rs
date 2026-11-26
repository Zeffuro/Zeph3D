use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, Metadata},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{MAX_FILE_BYTES, read_file};

use crate::{Project, Scene, validate_scene_id};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SceneFile {
    id: String,
    path: String,
}

#[derive(Clone, Debug)]
struct Source {
    file: SceneFile,
    raw: blake3::Hash,
    length: usize,
    normalized: blake3::Hash,
}

#[derive(Clone, Debug, Default)]
pub struct SceneDocuments(BTreeMap<String, Source>);

impl Project {
    pub fn scene_documents(&self) -> &SceneDocuments {
        &self.scene_documents
    }
}

impl SceneDocuments {
    pub fn is_split(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn check(&self, directory: &Path) -> Result<()> {
        if self.is_split() {
            let root = root(directory)?;
            for source in self.0.values() {
                check_source(&root, source)?;
            }
        }
        Ok(())
    }

    pub fn fingerprint(&self, index: &[u8]) -> blake3::Hash {
        let index = blake3::hash(index);
        if !self.is_split() {
            return index;
        }
        let mut hash = blake3::Hasher::new_derive_key("Zeph project scene documents v1");
        hash.update(index.as_bytes());
        for source in self.0.values() {
            hash.update(source.raw.as_bytes());
        }
        hash.finalize()
    }

    pub(crate) fn record_validated_scenes(&mut self, scenes: &[Scene]) -> Result<()> {
        if self.is_split() {
            for scene in scenes {
                let source = self.0.get_mut(&scene.id).expect("resolved scene source");
                source.normalized = blake3::hash(&encode_scene(scene)?);
            }
        }
        Ok(())
    }
}

pub(crate) fn read(
    directory: &Path,
    files: Vec<SceneFile>,
) -> Result<(Vec<Scene>, SceneDocuments)> {
    ensure!(
        !files.is_empty(),
        "scene_files must include at least one scene"
    );
    let root = root(directory)?;
    let mut total = 0;
    let mut paths = HashSet::new();
    let mut scenes = Vec::new();
    let mut documents = SceneDocuments::default();
    for file in files {
        validate_scene_id(&file.id)?;
        ensure!(
            !documents.0.contains_key(&file.id),
            "duplicate scene ID {:?}",
            file.id
        );
        ensure!(
            paths.insert(file.path.to_ascii_lowercase()),
            "duplicate scene document path {:?}",
            file.path
        );
        let bytes = read_document(&root, &file.path)?;
        total = bounded_total(total, bytes.len())?;
        let scene: Scene = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse scene document {:?}", file.path))?;
        ensure!(
            scene.id == file.id,
            "scene document {:?} has ID {:?}, expected {:?}",
            file.path,
            scene.id,
            file.id
        );
        let raw = blake3::hash(&bytes);
        documents.0.insert(
            scene.id.clone(),
            Source {
                file,
                raw,
                length: bytes.len(),
                normalized: raw,
            },
        );
        scenes.push(scene);
    }
    Ok((scenes, documents))
}

pub struct PreparedManifest {
    bytes: Vec<u8>,
    documents: SceneDocuments,
    revision: Option<tempfile::TempDir>,
}

impl PreparedManifest {
    pub(crate) fn new(
        project: &Project,
        directory: &Path,
        inline: Vec<u8>,
        split: Option<&SceneDocuments>,
    ) -> Result<Self> {
        let Some(previous) = split else {
            return Ok(Self {
                bytes: inline,
                documents: SceneDocuments::default(),
                revision: None,
            });
        };
        let root = root(directory)?;
        let mut revision = None;
        let mut files = Vec::with_capacity(project.scenes.len());
        let mut documents = SceneDocuments::default();
        let mut total = 0;
        for (i, scene) in project.scenes.iter().enumerate() {
            let bytes = encode_scene(scene)?;
            let normalized = blake3::hash(&bytes);
            let source = match previous
                .0
                .get(&scene.id)
                .filter(|source| source.normalized == normalized)
            {
                Some(source) => {
                    check_source(&root, source)?;
                    source.clone()
                }
                None => {
                    if revision.is_none() {
                        revision = Some(scene_revision(&root)?);
                    }
                    let directory = revision.as_ref().expect("created scene revision").path();
                    let stem = &scene.id[..scene.id.len().min(48)];
                    let name = format!("{:04}-{stem}.json", i + 1);
                    let mut file = File::create_new(directory.join(&name))?;
                    file.write_all(&bytes)?;
                    file.sync_all()?;
                    let revision_name = directory
                        .file_name()
                        .and_then(|name| name.to_str())
                        .context("invalid scene revision directory")?;
                    let file = SceneFile {
                        id: scene.id.clone(),
                        path: format!("scenes/{revision_name}/{name}"),
                    };
                    Source {
                        file,
                        raw: normalized,
                        length: bytes.len(),
                        normalized,
                    }
                }
            };
            total = bounded_total(total, source.length)?;
            files.push(source.file.clone());
            documents.0.insert(scene.id.clone(), source);
        }
        #[cfg(unix)]
        if let Some(revision) = &revision {
            File::open(revision.path())?.sync_all()?;
            File::open(root.join("scenes"))?.sync_all()?;
            File::open(&root)?.sync_all()?;
        }
        let mut index: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(&inline)?;
        index.remove("scenes");
        index.insert("scene_files".to_owned(), serde_json::to_value(files)?);
        let mut bytes = serde_json::to_vec_pretty(&index)?;
        bytes.push(b'\n');
        Ok(Self {
            bytes,
            documents,
            revision,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Keep a revision once its index has been atomically installed.
    pub fn commit(self) -> (Vec<u8>, SceneDocuments) {
        if let Some(revision) = self.revision {
            let _ = revision.keep();
        }
        (self.bytes, self.documents)
    }
}

fn encode_scene(scene: &Scene) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(scene)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn bounded_total(total: usize, length: usize) -> Result<usize> {
    total
        .checked_add(length)
        .filter(|&size| size <= MAX_FILE_BYTES)
        .context("scene documents exceed the project size limit")
}

fn root(directory: &Path) -> Result<PathBuf> {
    let directory = if directory.as_os_str().is_empty() {
        Path::new(".")
    } else {
        directory
    };
    fs::canonicalize(directory)
        .with_context(|| format!("resolve project directory {}", directory.display()))
}

fn scene_revision(root: &Path) -> Result<tempfile::TempDir> {
    let path = root.join("scenes");
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).with_context(|| format!("create {}", path.display())),
    }
    let metadata = fs::symlink_metadata(&path)?;
    ensure!(
        metadata.is_dir() && !linked(&metadata),
        "scene directory must be an ordinary directory"
    );
    tempfile::Builder::new()
        .prefix("revision-")
        .tempdir_in(&path)
        .context("stage scene revision")
}

fn check_source(root: &Path, source: &Source) -> Result<()> {
    let bytes = read_document(root, &source.file.path)?;
    ensure!(
        blake3::hash(&bytes) == source.raw,
        "scene document {:?} changed on disk",
        source.file.path
    );
    Ok(())
}

fn read_document(root: &Path, relative: &str) -> Result<Vec<u8>> {
    let Some(rest) = relative.strip_prefix("scenes/") else {
        anyhow::bail!("scene document must be relative to scenes/: {relative:?}");
    };
    ensure!(
        rest.ends_with(".json"),
        "scene document must be a .json file: {relative:?}"
    );
    let mut path = root.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        ensure!(
            !part.is_empty()
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')),
            "invalid scene document path {relative:?}"
        );
        path.push(part);
        let metadata =
            fs::symlink_metadata(&path).with_context(|| format!("inspect {}", path.display()))?;
        ensure!(
            !linked(&metadata)
                && if parts.peek().is_some() {
                    metadata.is_dir()
                } else {
                    metadata.is_file()
                },
            "scene document path must use ordinary files and directories: {}",
            path.display()
        );
    }
    let resolved = fs::canonicalize(&path)?;
    ensure!(
        resolved == path,
        "scene document resolves to a different path: {}",
        path.display()
    );
    read_file(&resolved).with_context(|| format!("read scene document {}", path.display()))
}

fn linked(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str =
        r#"{"id":"room","title":"Room","background":[0,0,0],"geometry":{"type":"triangle"}}"#;

    fn index(path: &str, id: &str) -> Vec<u8> {
        serde_json::to_vec(
            &serde_json::json!({"version":1,"title":"Indexed", "default_scene":"room",
            "scene_files":[{"id":id,"path":path}]}),
        )
        .unwrap()
    }

    #[test]
    fn split_scene_paths_and_ids_are_validated_before_the_project_opens() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        fs::create_dir(root.join("scenes"))?;
        fs::write(root.join("scenes/room.json"), SCENE)?;
        let good = index("scenes/room.json", "room");
        assert!(Project::read_manifest(good.as_slice()).is_err());
        assert_eq!(
            Project::read_manifest_from(root, good.as_slice())?.scenes[0].id,
            "room"
        );
        for path in [
            "scenes/../room.json",
            "scenes//room.json",
            "scenes\\room.json",
            "/scenes/room.json",
            "scenes/C:room.json",
        ] {
            let invalid = index(path, "room");
            assert!(
                Project::read_manifest_from(root, invalid.as_slice()).is_err(),
                "{path}"
            );
        }
        let mismatch = index("scenes/room.json", "incorrect");
        let err = Project::read_manifest_from(root, mismatch.as_slice()).unwrap_err();
        assert!(format!("{err:#}").contains("expected \"incorrect\""));
        #[cfg(unix)]
        {
            fs::write(root.join("outside.json"), SCENE)?;
            std::os::unix::fs::symlink("../outside.json", root.join("scenes/linked.json"))?;
            let linked = index("scenes/linked.json", "room");
            assert!(Project::read_manifest_from(root, linked.as_slice()).is_err());
        }
        Ok(())
    }
}
