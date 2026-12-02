use std::{
    collections::HashMap,
    fs::File,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, MAX_SCRIPT_SOURCE_BYTES, RuntimeAssetDir, runtime_relative_path};

use super::{
    import::prepare_parent, jobs::check_regular, runtime_move::lock_runtime_locations, source,
};
use crate::editor::script_editor::ScriptFile;

#[cfg(test)]
mod tests;

const MAX_NAMES: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Luau,
    Lua,
    Rust,
    Wgsl,
}

impl Kind {
    fn from_path(path: &Path) -> Option<Self> {
        Some(match source::extension(path).as_str() {
            "luau" => Self::Luau,
            "lua" => Self::Lua,
            "rs" => Self::Rust,
            "wgsl" => Self::Wgsl,
            _ => return None,
        })
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Luau | Self::Lua => "script/",
            Self::Rust => "plugin/",
            Self::Wgsl => "shader/",
        }
    }
}

pub(in crate::editor) fn is_source(path: &Path) -> bool {
    Kind::from_path(path).is_some()
}

pub(super) fn read_text(path: &Path) -> Result<String> {
    check_regular(path)?;
    let mut bytes = Vec::new();
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "Expected an ordinary source file"
    );
    file.take(MAX_SCRIPT_SOURCE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_SCRIPT_SOURCE_BYTES,
        "Source exceeds the 64 KiB limit"
    );
    ensure!(!bytes.contains(&0), "Source contains a NUL byte");
    String::from_utf8(bytes).context("Source must be UTF-8")
}

pub(super) struct Stage {
    assets: RuntimeAssetDir,
    reserved: HashMap<AssetId, String>,
}

pub(super) struct Prepared {
    pub input: PathBuf,
    file: ScriptFile,
    relative: PathBuf,
    source: Option<String>,
}

pub(super) enum Import {
    File(Prepared),
    #[cfg(feature = "wasm")]
    Rust(RustImport),
}

#[derive(Default)]
pub(in crate::editor) struct Completed {
    pub files: Vec<ScriptFile>,
    pub errors: Vec<String>,
    #[cfg(feature = "wasm")]
    pub rust: Vec<RustImport>,
}

#[cfg(feature = "wasm")]
pub(in crate::editor) struct RustImport {
    pub input: PathBuf,
    pub name: String,
    pub source: String,
}

impl Stage {
    pub fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            assets: RuntimeAssetDir::open(&root.join("assets"))?,
            reserved: HashMap::new(),
        })
    }

    pub fn prepare(&mut self, root: &Path, path: &Path) -> Result<Import> {
        let kind =
            Kind::from_path(path).context("Choose Luau, compatible Lua, Rust or WGSL source")?;
        let text = read_text(path)?;
        if let Some((file, relative)) = self.project_source(root, path, kind) {
            return Ok(Import::File(Prepared {
                input: path.to_owned(),
                file,
                relative,
                source: None,
            }));
        }
        let name = source::suggest_import_name(path)?;
        if kind == Kind::Rust {
            #[cfg(not(feature = "wasm"))]
            anyhow::bail!(
                "Open this project in a WebAssembly-enabled editor to import Rust source"
            );
            #[cfg(feature = "wasm")]
            return Ok(Import::Rust(RustImport {
                input: path.to_owned(),
                name: rust_name(&name),
                source: text,
            }));
        }
        for number in 1..=MAX_NAMES {
            let prefix = kind.prefix();
            let id = AssetId::parse(if number == 1 {
                format!("{prefix}{name}")
            } else {
                format!("{prefix}{name}-{number}")
            })?;
            let Ok(relative) = self.assets.relative_path(&id) else {
                continue;
            };
            let relative = Path::new("assets").join(relative.as_ref());
            if let Some(previous) = self.reserved.get(&id) {
                if previous == &text {
                    return Ok(Import::File(Prepared {
                        input: path.to_owned(),
                        file: id.into(),
                        relative,
                        source: None,
                    }));
                }
                continue;
            }
            prepare_parent(root, &relative, false)?;
            let target = root.join(&relative);
            match target.symlink_metadata() {
                Ok(_) => {
                    if read_text(&target).is_ok_and(|previous| previous == text) {
                        return Ok(Import::File(Prepared {
                            input: path.to_owned(),
                            file: id.into(),
                            relative,
                            source: None,
                        }));
                    }
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    if relative != Path::new("assets").join(runtime_relative_path(&id)?) {
                        continue;
                    }
                    self.reserved.insert(id.clone(), text.clone());
                    return Ok(Import::File(Prepared {
                        input: path.to_owned(),
                        file: id.into(),
                        relative,
                        source: Some(text),
                    }));
                }
                Err(error) => return Err(error.into()),
            }
        }
        anyhow::bail!("No available project source name for {name:?}")
    }

    fn project_source(
        &self,
        root: &Path,
        path: &Path,
        kind: Kind,
    ) -> Option<(ScriptFile, PathBuf)> {
        let relative = path.strip_prefix(root).ok()?.to_owned();
        if kind == Kind::Rust {
            #[cfg(feature = "wasm")]
            return existing_rust(root, &relative, path).map(|file| (file, relative));
            #[cfg(not(feature = "wasm"))]
            return None;
        }
        let asset_path = relative.strip_prefix("assets").ok()?;
        let portable = asset_path.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
        let id = self.assets.registered_id(&portable).cloned().or_else(|| {
            let stem = portable.strip_suffix(if kind == Kind::Wgsl { ".wgsl" } else { ".luau" })?;
            AssetId::parse(stem).ok()
        })?;
        (id.as_str().starts_with(kind.prefix()) && self.assets.require(&id).ok()?.as_path() == path)
            .then_some((id.into(), relative))
    }
}

#[cfg(feature = "wasm")]
fn existing_rust(root: &Path, relative: &Path, path: &Path) -> Option<ScriptFile> {
    let relative = relative.strip_prefix("source/rust").ok()?;
    let mut parts = relative.components();
    let name = parts.next()?.as_os_str().to_str()?;
    if parts.next()?.as_os_str() != "src" {
        return None;
    }
    let module = parts.as_path();
    let id = AssetId::parse(format!("plugin/{name}")).ok()?;
    let resolved = crate::editor::project_rust::sources::path(root, &id, module).ok()?;
    (resolved == path).then(|| ScriptFile {
        id,
        module: (module != Path::new("lib.rs")).then(|| module.to_owned()),
    })
}

#[cfg(feature = "wasm")]
fn rust_name(name: &str) -> String {
    use crate::editor::project_rust::sources::module_name;

    let mut name = name.replace('-', "_");
    name.truncate(35);
    if module_name(&name).is_err() {
        name.insert_str(0, "src_");
    }
    name
}

impl Prepared {
    pub fn install(self, root: &Path) -> Result<(ScriptFile, PathBuf)> {
        if let Some(source) = self.source {
            prepare_parent(root, &self.relative, true)?;
            let assets = root.join("assets");
            let _registry = lock_runtime_locations(&assets)?;
            let dir = RuntimeAssetDir::open(&assets)?;
            let relative = dir.relative_path(&self.file.id)?;
            ensure!(
                Path::new("assets").join(relative.as_ref()) == self.relative,
                "The asset location changed. Drop the source again."
            );
            dir.validate_destination(&self.file.id, &relative)?;
            let target = root.join(&self.relative);
            let mut stage =
                tempfile::NamedTempFile::new_in(target.parent().context("Missing source parent")?)?;
            stage.write_all(source.as_bytes())?;
            stage.as_file().sync_all()?;
            stage
                .persist_noclobber(&target)
                .with_context(|| format!("Copy {} without overwriting", self.relative.display()))?;
        } else {
            prepare_parent(root, &self.relative, false)?;
            check_regular(&root.join(&self.relative))?;
        }
        Ok((self.file, self.relative))
    }
}
