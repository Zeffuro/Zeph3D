use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fs::{self, Metadata},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{AssetId, read_bounded_file};

pub const RUNTIME_LOCATIONS_FILE: &str = ".zeph-runtime-locations.json";
const VERSION: u32 = 1;
const MAX_LOCATIONS: usize = 4096;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_PATH: usize = 1024;
const MAX_DEPTH: usize = 32;

#[derive(PartialEq, Eq)]
pub struct RuntimeAssetDir {
    root: PathBuf,
    locations: BTreeMap<AssetId, String>,
    owners: HashMap<String, AssetId>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    version: u32,
    locations: Vec<Location>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Location {
    id: AssetId,
    path: String,
}

impl RuntimeAssetDir {
    pub fn load_project_shader(&self, id: &AssetId) -> Result<String> {
        ensure!(
            id.as_str().starts_with("shader/"),
            "expected a shader/ asset ID"
        );
        let path = self.require(id)?;
        String::from_utf8(read_bounded_file(&path, 64 * 1024)?)
            .with_context(|| format!("shader source {} must be UTF-8", path.display()))
    }

    pub fn open(directory: &Path) -> Result<Self> {
        let directory = if directory.is_absolute() {
            directory.to_owned()
        } else {
            std::env::current_dir()?.join(directory)
        };
        let name = directory
            .file_name()
            .context("missing runtime asset directory name")?;
        let parent = directory
            .parent()
            .context("missing runtime asset directory parent")?;
        let root = parent
            .canonicalize()
            .with_context(|| format!("find project directory {}", parent.display()))?
            .join(name);
        inspect(&root, true, "runtime asset directory")?;
        let mut result = Self {
            root,
            locations: BTreeMap::new(),
            owners: HashMap::new(),
        };
        let Some(path) = result.checked_path(RUNTIME_LOCATIONS_FILE, "runtime asset locations")?
        else {
            return Ok(result);
        };
        let registry: Registry = serde_json::from_slice(&read_bounded_file(&path, MAX_BYTES)?)
            .with_context(|| format!("read {}", path.display()))?;
        ensure!(
            registry.version == VERSION,
            "unsupported runtime asset locations version {}",
            registry.version
        );
        ensure!(
            registry.locations.len() <= MAX_LOCATIONS,
            "too many runtime asset locations"
        );
        for Location { id, path } in registry.locations {
            validate_runtime_path(&id, &path)?;
            ensure!(
                !result.locations.contains_key(&id),
                "duplicate runtime asset ID {id}"
            );
            let key = path_key(&path).into_owned();
            ensure!(
                !result.owners.contains_key(&key),
                "duplicate runtime asset path {path:?}"
            );
            result.owners.insert(key, id.clone());
            result.locations.insert(id, path);
        }
        Ok(result)
    }

    pub fn registered_id(&self, relative: &str) -> Option<&AssetId> {
        self.owners.get(path_key(relative).as_ref())
    }

    pub fn relative_path(&self, id: &AssetId) -> Result<Cow<'_, str>> {
        if let Some(path) = self.locations.get(id) {
            return Ok(Cow::Borrowed(path));
        }
        let path = canonical_relative(id)?;
        self.check_owner(id, &path)?;
        Ok(Cow::Owned(path))
    }

    pub fn require(&self, id: &AssetId) -> Result<PathBuf> {
        let label = runtime_label(id)?;
        let relative = self.relative_path(id)?;
        self.checked_path(&relative, &label)?
            .ok_or_else(|| std::io::Error::from(ErrorKind::NotFound))
            .with_context(|| {
                format!(
                    "find {label} at {}",
                    self.root.join(relative.as_ref()).display()
                )
            })
    }

    pub fn validate_destination(&self, id: &AssetId, relative: &str) -> Result<()> {
        validate_runtime_path(id, relative)?;
        self.check_owner(id, relative)?;
        self.checked_path(relative, &runtime_label(id)?)?;
        Ok(())
    }

    pub fn set_path(&mut self, id: &AssetId, relative: &str) -> Result<()> {
        self.validate_destination(id, relative)?;
        let canonical = canonical_relative(id)?;
        if relative == canonical {
            if let Some(old) = self.locations.remove(id) {
                self.owners.remove(path_key(&old).as_ref());
            }
        } else {
            ensure!(
                self.locations.len() < MAX_LOCATIONS || self.locations.contains_key(id),
                "too many runtime asset locations"
            );
            if let Some(old) = self.locations.insert(id.clone(), relative.to_owned()) {
                self.owners.remove(path_key(&old).as_ref());
            }
            self.owners
                .insert(path_key(relative).into_owned(), id.clone());
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let registry = Registry {
            version: VERSION,
            locations: self
                .locations
                .iter()
                .map(|(id, path)| Location {
                    id: id.clone(),
                    path: path.clone(),
                })
                .collect(),
        };
        let bytes = serde_json::to_vec_pretty(&registry)?;
        ensure!(
            bytes.len() <= MAX_BYTES,
            "runtime asset locations exceed the size limit"
        );
        Ok(bytes)
    }

    fn check_owner(&self, id: &AssetId, relative: &str) -> Result<()> {
        if let Some(owner) = self.registered_id(relative) {
            ensure!(
                owner == id,
                "runtime asset path {relative:?} is registered to {owner}, not {id}"
            );
        }
        Ok(())
    }

    fn checked_path(&self, relative: &str, label: &str) -> Result<Option<PathBuf>> {
        let mut path = self.root.clone();
        if !inspect(&path, true, label)? {
            return Ok(None);
        }
        let mut components = relative.split('/').peekable();
        while let Some(component) = components.next() {
            path.push(component);
            if !inspect(&path, components.peek().is_some(), label)? {
                path.pop();
                canonical_path(&path, label)?;
                return Ok(None);
            }
        }
        canonical_path(&path, label).map(Some)
    }
}

pub fn runtime_relative_path(id: &AssetId) -> Result<PathBuf> {
    Ok(PathBuf::from(canonical_relative(id)?))
}

pub fn validate_runtime_path(id: &AssetId, relative: &str) -> Result<()> {
    let (_, extension) = runtime_kind(id)?;
    ensure!(
        relative.len() <= MAX_PATH
            && relative.split('/').count() <= MAX_DEPTH
            && relative.split('/').all(valid_component),
        "invalid runtime asset path {relative:?}"
    );
    ensure!(
        !relative
            .split('/')
            .next()
            .is_some_and(|component| component.eq_ignore_ascii_case(RUNTIME_LOCATIONS_FILE)),
        "runtime asset location metadata path is reserved"
    );
    ensure!(
        Path::new(relative)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension)),
        "runtime asset {id} needs a .{extension} file"
    );
    Ok(())
}

fn canonical_relative(id: &AssetId) -> Result<String> {
    let (_, extension) = runtime_kind(id)?;
    Ok(format!("{id}.{extension}"))
}

fn runtime_label(id: &AssetId) -> Result<String> {
    let (label, _) = runtime_kind(id)?;
    Ok(format!("{label} {id}"))
}

fn runtime_kind(id: &AssetId) -> Result<(&'static str, &'static str)> {
    match id.as_str().split_once('/').map(|(kind, _)| kind) {
        Some("audio") => Ok(("audio asset", "wav")),
        Some("script") => Ok(("script asset", "luau")),
        Some("plugin") => Ok(("Wasm plugin asset", "wasm")),
        Some("ui") => Ok(("runtime UI document", "json")),
        Some("shader") => Ok(("project surface shader", "wgsl")),
        _ => anyhow::bail!("asset ID {id} does not name a runtime asset"),
    }
}

fn valid_component(component: &str) -> bool {
    if component.is_empty()
        || component.len() > 255
        || component.ends_with(['.', ' '])
        || component.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return false;
    }
    let stem = component.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_ascii_uppercase();
    !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

fn path_key(relative: &str) -> Cow<'_, str> {
    if cfg!(windows) {
        Cow::Owned(relative.to_uppercase())
    } else {
        Cow::Borrowed(relative)
    }
}

fn canonical_path(path: &Path, label: &str) -> Result<PathBuf> {
    let resolved = path
        .canonicalize()
        .with_context(|| format!("find {label}"))?;
    ensure!(resolved == path, "{label} resolves to a different path");
    Ok(resolved)
}

fn inspect(path: &Path, directory: bool, label: &str) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
    };
    ensure!(
        !is_link(&metadata),
        "{label} resolves to a different path: {}",
        path.display()
    );
    if directory {
        ensure!(
            metadata.is_dir(),
            "{} must be an ordinary runtime asset directory",
            path.display()
        );
    } else {
        ensure!(
            metadata.is_file(),
            "{label} is not a regular file: {}",
            path.display()
        );
    }
    Ok(true)
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_portable_runtime_paths_against_their_ids() -> Result<()> {
        let id = AssetId::parse("audio/loop")?;
        for path in ["Moved Sounds/Écho.WAV", "loop.wav"] {
            validate_runtime_path(&id, path)?;
        }
        for path in [
            "/loop.wav",
            "C:/loop.wav",
            "folder\\loop.wav",
            "folder/../loop.wav",
            "folder/./loop.wav",
            "folder//loop.wav",
            "folder./loop.wav",
            "folder /loop.wav",
            "LPT¹/loop.wav",
            "aux.wav",
            "loop.wav:alternate",
            "loop.wav ",
            "loop.luau",
        ] {
            assert!(validate_runtime_path(&id, path).is_err(), "{path}");
        }
        assert!(validate_runtime_path(&AssetId::parse("mesh/loop")?, "loop.wav").is_err());
        let ui = AssetId::parse("ui/hud")?;
        assert!(validate_runtime_path(&ui, RUNTIME_LOCATIONS_FILE).is_err());
        assert!(validate_runtime_path(&ui, ".zeph-runtime-locations.json/hud.json").is_err());
        assert!(validate_runtime_path(&ui, ".ZEPH-RUNTIME-LOCATIONS.JSON").is_err());
        Ok(())
    }
}
