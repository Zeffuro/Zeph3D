use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use same_file::Handle;
use zeph_asset::{AssetId, MAX_SCRIPT_SOURCE_BYTES};

use super::{MAX_ENTRIES, MAX_SOURCES, checked_metadata, discover, path, read_source};
use crate::editor::project_rust::ModuleName;

pub(in crate::editor) fn lock_entry(entry: &Path) -> Result<fs::File> {
    let temporary = std::env::temp_dir().canonicalize()?;
    let identity = blake3::hash(entry.as_os_str().as_encoded_bytes());
    let path = temporary.join(format!("zeph3d-rust-{identity}.lock"));
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    let file = match options.clone().create_new(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            ensure!(
                checked_metadata(&path)?.is_file(),
                "Rust source lock is not a file"
            );
            options.open(&path)?
        }
        Err(error) => return Err(error).context("Open the Rust source lock"),
    };
    file.try_lock()
        .context("Another editor is saving this Rust crate")?;
    Ok(file)
}

pub(in crate::editor) fn module_name(name: &str) -> Result<PathBuf> {
    let portable = ModuleName::parse(name)?;
    ensure!(
        syn::parse_str::<syn::Ident>(name).is_ok() && !matches!(name, "gen" | "lib"),
        "'{name}' is reserved. Choose another module name."
    );
    Ok(PathBuf::from(format!("{}.rs", portable.as_str())))
}

#[cfg(test)]
fn create_module(
    root: &Path,
    id: &AssetId,
    name: &str,
    entry_source: Option<(&Path, &str, &str)>,
    save_entry: impl FnOnce(&Path, &str, &str) -> Result<()>,
) -> Result<(PathBuf, String)> {
    create_module_with_source(root, id, name, entry_source, "", save_entry)
}

pub(in crate::editor) fn create_module_with_source(
    root: &Path,
    id: &AssetId,
    name: &str,
    entry_source: Option<(&Path, &str, &str)>,
    module_source: &str,
    save_entry: impl FnOnce(&Path, &str, &str) -> Result<()>,
) -> Result<(PathBuf, String)> {
    ensure!(
        module_source.len() <= MAX_SCRIPT_SOURCE_BYTES && !module_source.contains('\0'),
        "Expected Rust source within 64 KiB without NUL bytes"
    );
    let relative = module_name(name)?;
    let entry = path(root, id, Path::new("lib.rs"))?;
    let _lock = lock_entry(&entry)?;
    let saved = read_source(&entry)?;
    let source = if let Some((expected_path, expected_source, draft)) = entry_source {
        ensure!(
            entry == expected_path && saved == expected_source,
            "lib.rs changed on disk. Resolve those changes before creating a module."
        );
        draft
    } else {
        &saved
    };
    let updated = declare_module(source, name)?;
    let directory = entry.parent().context("Missing Rust source directory")?;
    let module = directory.join(&relative);
    let scan = discover(root, id, true)?;
    ensure!(
        scan.sources.len() < MAX_SOURCES,
        "The crate already has {MAX_SOURCES} module files"
    );
    ensure!(
        scan.remaining > 0,
        "The Rust source tree already has {MAX_ENTRIES} entries"
    );
    ensure_available(directory, &relative, name)?;

    let mut stage = tempfile::NamedTempFile::new_in(directory)?;
    stage.write_all(module_source.as_bytes())?;
    stage.as_file().sync_all()?;
    let own_file = stage
        .persist_noclobber(&module)
        .with_context(|| format!("Create {}", relative.display()))?;
    let owner = Handle::from_file(own_file);
    if let Err(error) = save_entry(&entry, &saved, &updated) {
        rollback_module(&module, owner, module_source)
            .with_context(|| format!("{error:#}. Review the new file at {}", module.display()))?;
        return Err(error);
    }
    Ok((relative, updated))
}

fn declare_module(source: &str, name: &str) -> Result<String> {
    ensure!(
        source.len() <= MAX_SCRIPT_SOURCE_BYTES,
        "lib.rs exceeds the 64 KiB source limit"
    );
    let file =
        syn::parse_file(source).context("Fix the syntax in lib.rs before creating a module")?;
    ensure!(
        !file.items.iter().any(|item| matches!(item, syn::Item::Mod(module) if module.ident.to_string().trim_start_matches("r#") == name)),
        "lib.rs already declares the '{name}' module"
    );
    let mut updated = source.to_owned();
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push_str(newline);
    }
    updated.push_str(&format!("mod {name};{newline}"));
    ensure!(
        updated.len() <= MAX_SCRIPT_SOURCE_BYTES,
        "The declaration would exceed the 64 KiB limit in lib.rs"
    );
    Ok(updated)
}

fn ensure_available(directory: &Path, relative: &Path, name: &str) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let existing = entry.file_name();
        ensure!(
            !existing.eq_ignore_ascii_case(relative.as_os_str()),
            "{} already exists in the crate",
            relative.display()
        );
        if existing.eq_ignore_ascii_case(name) && entry.file_type()?.is_dir() {
            for child in fs::read_dir(entry.path())? {
                ensure!(
                    !child?.file_name().eq_ignore_ascii_case("mod.rs"),
                    "{name}/mod.rs already exists in the crate"
                );
            }
        }
    }
    Ok(())
}

fn rollback_module(path: &Path, owner: io::Result<Handle>, source: &str) -> Result<()> {
    let metadata = checked_metadata(path)?;
    ensure!(
        metadata.is_file()
            && metadata.len() == source.len() as u64
            && Handle::from_path(path)? == owner?
            && read_source(path)? == source,
        "The module file changed during creation and was kept"
    );
    fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
mod tests;
