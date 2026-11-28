use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::{AssetId, RuntimeAssetDir, read_bounded_file};

pub const MAX_SCRIPT_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_WASM_PLUGIN_BYTES: usize = 64 * 1024;
const WASM_HEADER: &[u8] = b"\0asm\x01\0\0\0";

pub fn load_script(project_directory: &Path, id: &AssetId) -> Result<String> {
    RuntimeAssetDir::open(&project_directory.join("assets"))?.load_script(id)
}

pub fn load_wasm_plugin(project_directory: &Path, id: &AssetId) -> Result<Vec<u8>> {
    RuntimeAssetDir::open(&project_directory.join("assets"))?.load_wasm_plugin(id)
}

impl RuntimeAssetDir {
    pub fn load_script(&self, id: &AssetId) -> Result<String> {
        id.script_relative_path()?;
        let path = self.require(id)?;
        let bytes = read_bounded_file(&path, MAX_SCRIPT_SOURCE_BYTES)
            .with_context(|| format!("read script asset {id}"))?;
        ensure!(!bytes.contains(&0), "script asset {id} contains a NUL byte");
        String::from_utf8(bytes).with_context(|| format!("script asset {id} is not valid UTF-8"))
    }

    pub fn load_wasm_plugin(&self, id: &AssetId) -> Result<Vec<u8>> {
        id.plugin_relative_path()?;
        let path = self.require(id)?;
        let bytes = read_bounded_file(&path, MAX_WASM_PLUGIN_BYTES)
            .with_context(|| format!("read Wasm plugin asset {id}"))?;
        ensure!(
            bytes.starts_with(WASM_HEADER),
            "Wasm plugin asset {id} has an invalid core Wasm header"
        );
        Ok(bytes)
    }
}
