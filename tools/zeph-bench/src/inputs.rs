use std::fs::{self, File, FileType};
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, PartialEq, Serialize)]
pub(crate) struct Inputs {
    pub(crate) player_blake3: String,
    pub(crate) project_blake3: String,
    pub(crate) assets: Vec<Asset>,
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
                && self.assets.iter().all(|asset| {
                    !asset.path.is_empty() && blake3::Hash::from_hex(&asset.blake3).is_ok()
                })
                && self
                    .assets
                    .windows(2)
                    .all(|pair| pair[0].path < pair[1].path),
            "invalid benchmark input fingerprints"
        );
        Ok(())
    }
}

pub(crate) fn fingerprint(player: &Path, project: &Path) -> Result<Inputs> {
    let player_blake3 = hash_file(player)?;
    let project_blake3 = hash_file(&project.join("project.json"))?;
    let mut assets = Vec::new();
    let directory = project.join("assets");
    match fs::symlink_metadata(&directory) {
        Ok(metadata) => visit(project, &directory, metadata.file_type(), &mut assets)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("inspect {}", directory.display()));
        }
    }
    assets.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(Inputs {
        player_blake3,
        project_blake3,
        assets,
    })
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
        let before = fingerprint(&player, &project).unwrap();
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
        assert!(fingerprint(&player, &project).unwrap() != before);
    }
}
