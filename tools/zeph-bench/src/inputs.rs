use std::fs::{self, File, FileType};
use std::io::{BufReader, ErrorKind};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, PartialEq, Serialize)]
pub(crate) struct Inputs {
    pub(crate) player_blake3: String,
    pub(crate) project_blake3: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) camera_path_blake3: Option<String>,
    pub(crate) assets: Vec<Asset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) scene_documents: Vec<Asset>,
}

#[derive(Deserialize, PartialEq, Serialize)]
pub(crate) struct Asset {
    path: String,
    blake3: String,
}

impl Inputs {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            blake3::Hash::from_hex(&self.player_blake3).is_ok()
                && blake3::Hash::from_hex(&self.project_blake3).is_ok()
                && self
                    .camera_path_blake3
                    .as_deref()
                    .is_none_or(|hash| blake3::Hash::from_hex(hash).is_ok())
                && [&self.assets, &self.scene_documents]
                    .into_iter()
                    .all(|files| {
                        files.iter().all(|file| {
                            !file.path.is_empty() && blake3::Hash::from_hex(&file.blake3).is_ok()
                        }) && files.windows(2).all(|pair| pair[0].path < pair[1].path)
                    }),
            "invalid benchmark input fingerprints"
        );
        Ok(())
    }
}

pub(crate) fn fingerprint(
    player: &Path,
    project: &Path,
    camera_path: Option<&Path>,
) -> Result<Inputs> {
    let player_blake3 = hash_file(player)?;
    let manifest = zeph_fs::project_manifest_path(project);
    let root = manifest
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let project_blake3 = hash_file(&manifest)?;
    let camera_path_blake3 = camera_path.map(hash_file).transpose()?;
    Ok(Inputs {
        player_blake3,
        project_blake3,
        camera_path_blake3,
        assets: fingerprint_directory(root, "assets")?,
        scene_documents: fingerprint_scene_documents(root, &manifest)?,
    })
}

fn fingerprint_scene_documents(root: &Path, manifest: &Path) -> Result<Vec<Asset>> {
    if !root.join("scenes").try_exists()? {
        return Ok(Vec::new());
    }
    #[derive(Deserialize)]
    struct Index {
        scene_files: Option<Vec<SceneFile>>,
    }
    #[derive(Deserialize)]
    struct SceneFile {
        path: String,
    }
    let index: Index = serde_json::from_reader(BufReader::new(File::open(manifest)?))
        .context("read benchmark scene document index")?;
    let Some(references) = index.scene_files else {
        return Ok(Vec::new());
    };
    let root = root.canonicalize()?;
    let mut files = Vec::with_capacity(references.len());
    for SceneFile { path } in references {
        ensure!(
            path.starts_with("scenes/")
                && path.ends_with(".json")
                && path.split('/').all(|segment| !segment.is_empty()
                    && !segment.ends_with('.')
                    && segment
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))),
            "invalid benchmark scene document path {path:?}"
        );
        let full = root.join(&path);
        ensure!(
            full.canonicalize()? == full,
            "scene document resolves to a different path: {path:?}"
        );
        files.push(Asset {
            blake3: hash_file(&full)?,
            path,
        });
    }
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn fingerprint_directory(root: &Path, name: &str) -> Result<Vec<Asset>> {
    let mut files = Vec::new();
    let directory = root.join(name);
    match fs::symlink_metadata(&directory) {
        Ok(metadata) => visit(root, &directory, metadata.file_type(), &mut files)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("inspect {}", directory.display()));
        }
    }
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn visit(project: &Path, path: &Path, kind: FileType, assets: &mut Vec<Asset>) -> Result<()> {
    if kind.is_dir() {
        let entries = fs::read_dir(path).with_context(|| format!("read {}", path.display()))?;
        for entry in entries {
            let entry = entry.with_context(|| format!("read entry in {}", path.display()))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .with_context(|| format!("inspect {}", path.display()))?;
            visit(project, &path, kind, assets)?;
        }
    } else if kind.is_file() {
        let relative = path.strip_prefix(project)?;
        let name = relative
            .iter()
            .map(|component| component.to_str().context("asset path must be UTF-8"))
            .collect::<Result<Vec<_>>>()?
            .join("/");
        assets.push(Asset {
            path: name,
            blake3: hash_file(path)?,
        });
    } else {
        bail!(
            "asset entry must be a regular file or directory: {}",
            path.display()
        );
    }
    Ok(())
}

pub(crate) fn hash_file(path: &Path) -> Result<String> {
    let metadata = fs::metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    ensure!(
        metadata.is_file(),
        "{} must be a regular file",
        path.display()
    );
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    hasher
        .update_reader(file)
        .with_context(|| format!("hash {}", path.display()))?;
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_track_content_and_stable_relative_asset_order() {
        let temp = tempfile::tempdir().unwrap();
        let player = temp.path().join("player");
        let project = temp.path().join("project");
        let assets = project.join("assets/mesh");
        fs::create_dir_all(&assets).unwrap();
        fs::write(&player, b"player").unwrap();
        fs::write(project.join("project.json"), b"project").unwrap();
        fs::write(assets.join("z.zasset"), b"zz").unwrap();
        fs::write(assets.join("a.zasset"), b"aa").unwrap();
        let before = fingerprint(&player, &project, None).unwrap();
        assert!(fingerprint(&player, &project.join("project.json"), None).unwrap() == before);
        assert_eq!(
            before.player_blake3,
            blake3::hash(b"player").to_hex().as_str()
        );
        assert_eq!(
            before.project_blake3,
            blake3::hash(b"project").to_hex().as_str()
        );
        assert_eq!(before.assets[0].path, "assets/mesh/a.zasset");
        assert_eq!(before.assets[1].path, "assets/mesh/z.zasset");
        assert_eq!(
            before.assets[0].blake3,
            blake3::hash(b"aa").to_hex().as_str()
        );
        fs::write(assets.join("a.zasset"), b"ab").unwrap();
        assert!(fingerprint(&player, &project, None).unwrap() != before);
    }

    #[test]
    fn project_folder_fingerprints_use_the_preferred_descriptor_and_scene_index() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let player = root.join("player");
        let legacy = root.join("project.json");
        let descriptor = root.join("project.zephproject");
        let descriptor_bytes = br#"{"scene_files":[{"id":"room","path":"scenes/room.json"}]}"#;
        fs::create_dir(root.join("scenes"))?;
        fs::write(&player, b"player")?;
        fs::write(&legacy, b"{}")?;
        fs::write(&descriptor, descriptor_bytes)?;
        fs::write(root.join("scenes/room.json"), b"room")?;

        let input = fingerprint(&player, root, None)?;
        assert!(input == fingerprint(&player, &descriptor, None)?);
        assert_eq!(
            input.project_blake3,
            blake3::hash(descriptor_bytes).to_hex().as_str()
        );
        assert_eq!(input.scene_documents[0].path, "scenes/room.json");
        assert!(input != fingerprint(&player, &legacy, None)?);
        Ok(())
    }

    #[test]
    fn split_scene_document_changes_invalidate_fingerprints() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let player = root.join("player");
        let scene = root.join("scenes/room.json");
        fs::create_dir(root.join("scenes"))?;
        fs::write(&player, b"player")?;
        fs::write(
            root.join("project.json"),
            br#"{"scene_files":[{"id":"room","path":"scenes/room.json"}]}"#,
        )?;
        fs::write(&scene, b"first scene")?;
        let before = fingerprint(&player, root, None)?;
        fs::write(root.join("scenes/old-revision.json"), b"orphaned revision")?;
        assert!(fingerprint(&player, root, None)? == before);
        fs::write(&scene, b"modified scene")?;
        let after = fingerprint(&player, root, None)?;
        assert_eq!(before.project_blake3, after.project_blake3);
        assert_eq!(after.scene_documents[0].path, "scenes/room.json");
        assert!(before != after);
        Ok(())
    }
}
