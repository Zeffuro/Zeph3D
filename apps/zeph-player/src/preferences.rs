use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use zeph_render::settings::SettingsPatch;

pub(super) fn config_directory() -> Option<PathBuf> {
    let path = if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(env::var_os("HOME")?).join("Library/Application Support")
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?
    };
    Some(path.join("zeph3d"))
}

pub(super) fn project_path(project: &Path) -> Option<PathBuf> {
    let path = if project.is_dir() {
        project.join("project.json")
    } else {
        project.to_owned()
    };
    let canonical = path.canonicalize().ok()?;
    let hash = zeph_asset::content_hash(canonical.as_os_str().as_encoded_bytes());
    let id: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    Some(
        config_directory()?
            .join("player-settings")
            .join(format!("{id}.json")),
    )
}

pub(super) fn load(path: &Path) -> Result<SettingsPatch> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SettingsPatch::default());
        }
        Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
    };
    read_patch(file, path)
}

pub(super) fn load_profile(path: &Path, preferences: Option<&Path>) -> Result<SettingsPatch> {
    let profile = path
        .canonicalize()
        .with_context(|| format!("open settings profile {}", path.display()))?;
    ensure!(
        !preferences.is_some_and(|user| user.canonicalize().is_ok_and(|user| user == profile)),
        "settings profile and player preferences must use separate files"
    );
    let file =
        File::open(profile).with_context(|| format!("open settings profile {}", path.display()))?;
    read_patch(file, path)
}

fn read_patch(file: File, path: &Path) -> Result<SettingsPatch> {
    const LIMIT: u64 = 4096;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("read {}", path.display()))?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "{} exceeds 4 KiB",
        path.display()
    );
    serde_json::from_slice(&bytes).with_context(|| format!("decode {}", path.display()))
}

pub(super) fn save(path: &Path, before: SettingsPatch, after: SettingsPatch) -> Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut lock_name = path
        .file_name()
        .context("missing preference file name")?
        .to_owned();
    lock_name.push(".lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join(lock_name))?;
    lock.try_lock()
        .context("another player is saving these preferences")?;
    ensure!(load(path)? == before, "player preferences changed on disk");
    let mut stage = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(stage.as_file_mut(), &after)?;
    stage.write_all(b"\n")?;
    stage.as_file().sync_all()?;
    stage
        .persist(path)
        .with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_render::settings::SceneEffect;

    #[test]
    fn saving_preferences_rejects_stale_and_malformed_files() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("settings.json");
        let before = load(&path)?;
        let after = SettingsPatch {
            fog: Some(SceneEffect::Off),
            ..before
        };
        save(&path, before, after)?;
        assert_eq!(load(&path)?, after);
        assert!(save(&path, before, before).is_err());
        assert_eq!(load(&path)?, after);
        fs::write(&path, "{broken")?;
        assert!(save(&path, after, before).is_err());
        assert_eq!(fs::read_to_string(path)?, "{broken");
        Ok(())
    }

    #[test]
    fn explicitly_selected_profile_requires_a_distinct_valid_file() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("profile.json");
        assert!(load_profile(&path, None).is_err());
        fs::write(&path, "{broken")?;
        assert!(load_profile(&path, None).is_err());
        fs::write(&path, "{}")?;
        assert_eq!(load_profile(&path, None)?, SettingsPatch::default());
        let alias = directory.path().join(".").join("profile.json");
        assert!(load_profile(&path, Some(&alias)).is_err());
        assert_eq!(fs::read_to_string(path)?, "{}");
        Ok(())
    }
}
