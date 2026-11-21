use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::{AssetId, read_bounded_file};

const MAX_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_WASM_PLUGIN_BYTES: usize = 64 * 1024;
const WASM_HEADER: &[u8] = b"\0asm\x01\0\0\0";

pub fn load_script(project_directory: &Path, id: &AssetId) -> Result<String> {
    let bytes = load_code(
        project_directory,
        &id.script_relative_path()?,
        &format!("script asset {id}"),
        MAX_SOURCE_BYTES,
    )?;
    ensure!(!bytes.contains(&0), "script asset {id} contains a NUL byte");
    String::from_utf8(bytes).with_context(|| format!("script asset {id} is not valid UTF-8"))
}

pub fn load_wasm_plugin(project_directory: &Path, id: &AssetId) -> Result<Vec<u8>> {
    let label = format!("Wasm plugin asset {id}");
    let bytes = load_code(
        project_directory,
        &id.plugin_relative_path()?,
        &label,
        MAX_WASM_PLUGIN_BYTES,
    )?;
    ensure!(
        bytes.starts_with(WASM_HEADER),
        "{label} has an invalid core Wasm header"
    );
    Ok(bytes)
}

fn load_code(
    project_directory: &Path,
    relative: &Path,
    label: &str,
    limit: usize,
) -> Result<Vec<u8>> {
    let root = project_directory
        .canonicalize()
        .with_context(|| format!("find project directory {}", project_directory.display()))?;
    let path = root.join("assets").join(relative);
    let resolved = path
        .canonicalize()
        .with_context(|| format!("find {label}"))?;
    ensure!(resolved == path, "{label} resolves to a different path");
    ensure!(resolved.is_file(), "{label} is not a regular file");
    read_bounded_file(&resolved, limit).with_context(|| format!("read {label}"))
}
