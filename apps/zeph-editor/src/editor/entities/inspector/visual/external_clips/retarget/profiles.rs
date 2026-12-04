use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;
use zeph_asset::RetargetProfile;

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 64;

pub(super) fn entries(root: &Path) -> Result<Vec<String>> {
    let Some(directory) = directory(root, false)? else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    for entry in fs::read_dir(&directory).context("Read saved retarget mappings")? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().and_then(|file_name| {
            file_name
                .strip_prefix("mapping-")
                .and_then(|stem| stem.strip_suffix(".json"))
        }) else {
            continue;
        };
        if normalized(name).is_ok_and(|normalized| normalized == name)
            && entry.file_type()?.is_file()
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

pub(super) fn load(root: &Path, name: &str) -> Result<RetargetProfile> {
    let name = normalized(name)?;
    let directory = directory(root, false)?.context("There are no saved retarget mappings")?;
    let path = file_path(&directory, &name);
    let metadata =
        fs::symlink_metadata(&path).with_context(|| format!("Find saved mapping {name:?}"))?;
    ensure!(
        metadata.is_file(),
        "The saved mapping must be a regular file"
    );
    ensure!(
        metadata.len() <= MAX_FILE_BYTES,
        "The saved mapping is too large"
    );
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(&path)
        .with_context(|| format!("Open saved mapping {name:?}"))?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "The saved mapping is too large"
    );
    let profile: RetargetProfile =
        serde_json::from_slice(&bytes).with_context(|| format!("Read saved mapping {name:?}"))?;
    profile.validate()?;
    Ok(profile)
}

pub(super) fn save(root: &Path, name: &str, profile: &RetargetProfile) -> Result<()> {
    let name = normalized(name)?;
    profile.validate()?;
    let bytes = serde_json::to_vec_pretty(profile)?;
    ensure!(
        (bytes.len() as u64) < MAX_FILE_BYTES,
        "The saved mapping is too large"
    );
    let directory = directory(root, true)?.context("Create the saved retarget mappings folder")?;
    let mut stage = NamedTempFile::new_in(&directory).context("Prepare saved retarget mapping")?;
    stage.write_all(&bytes)?;
    stage.write_all(b"\n")?;
    stage.as_file().sync_all()?;
    match stage.persist_noclobber(file_path(&directory, &name)) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
            anyhow::bail!("A saved mapping named {name:?} already exists. Choose another name.")
        }
        Err(error) => Err(error.error).with_context(|| format!("Save mapping {name:?}")),
    }
}

fn normalized(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(
        (1..=MAX_NAME_BYTES).contains(&name.len())
            && name.bytes().any(|byte| byte.is_ascii_alphanumeric())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'-' | b'_')),
        "Use 1 to {MAX_NAME_BYTES} letters, digits, spaces, hyphens or underscores for the mapping name"
    );
    Ok(name.to_ascii_lowercase())
}

fn file_path(directory: &Path, name: &str) -> PathBuf {
    directory.join(format!("mapping-{name}.json"))
}

fn directory(root: &Path, create: bool) -> Result<Option<PathBuf>> {
    let mut directory = fs::canonicalize(root).context("Find the project folder")?;
    for folder in ["source", "retarget-profiles"] {
        let path = directory.join(folder);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error).with_context(|| format!("Create {folder} folder")),
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(metadata) => ensure!(metadata.is_dir(), "The {folder} folder must be a directory"),
            Err(error) if !create && error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("Open {folder} folder")),
        }
        let actual = fs::canonicalize(&path)?;
        ensure!(
            actual.parent() == Some(directory.as_path()),
            "The {folder} folder must be inside the project"
        );
        directory = actual;
    }
    Ok(Some(directory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_asset::RetargetJointMapping;

    fn profile() -> RetargetProfile {
        RetargetProfile {
            version: 1,
            donor_rig: "0".repeat(64),
            target_rig: "1".repeat(64),
            joints: vec![RetargetJointMapping {
                source: "root".into(),
                target: "Root".into(),
            }],
            translation: None,
            alignment_yaw_degrees: 0.0,
        }
    }

    #[test]
    fn retarget_profile_round_trips_without_replacing_a_saved_mapping() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        assert!(entries(root)?.is_empty());
        assert!(save(root, "../escape", &profile()).is_err());
        assert!(!root.join("source").exists());

        let original = profile();
        save(root, " Knight Walk ", &original)?;
        save(root, "idle", &original)?;
        let edited = RetargetProfile {
            alignment_yaw_degrees: 90.0,
            ..profile()
        };
        assert!(save(root, "KNIGHT WALK", &edited).is_err());
        assert_eq!(entries(root)?, ["idle", "knight walk"]);
        assert_eq!(load(root, "Knight Walk")?, original);

        let directory = directory(root, false)?.unwrap();
        fs::write(file_path(&directory, "malformed"), b"{}")?;
        File::create(file_path(&directory, "oversize"))?.set_len(MAX_FILE_BYTES + 1)?;
        fs::create_dir(file_path(&directory, "folder"))?;
        assert_eq!(
            entries(root)?,
            ["idle", "knight walk", "malformed", "oversize"]
        );
        for invalid in ["malformed", "oversize", "folder", "missing"] {
            assert!(load(root, invalid).is_err(), "accepted {invalid}");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn retarget_profile_refuses_linked_sources_and_profile_files() -> Result<()> {
        use std::os::unix::fs::symlink;

        let project = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let root = project.path();
        symlink(outside.path(), root.join("source"))?;
        assert!(save(root, "walk", &profile()).is_err());
        assert!(entries(root).is_err());
        assert!(!outside.path().join("retarget-profiles").exists());

        fs::remove_file(root.join("source"))?;
        save(root, "walk", &profile())?;
        let directory = directory(root, false)?.unwrap();
        symlink(
            file_path(&directory, "walk"),
            file_path(&directory, "linked"),
        )?;
        assert_eq!(entries(root)?, ["walk"]);
        assert!(load(root, "linked").is_err());
        Ok(())
    }
}
