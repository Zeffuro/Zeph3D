use std::collections::BTreeMap;

use anyhow::{Context, Result};
use zeph_asset::RuntimeAssetDir;

use crate::{Entity, Project};

pub(super) fn fingerprint<'a>(
    project: &Project,
    entities: impl Iterator<Item = &'a Entity>,
) -> Result<(BTreeMap<&'a str, String>, bool)> {
    let mut directory = None;
    let mut scripts = BTreeMap::new();
    let mut uses_luau = false;
    for entity in entities {
        let script = entity
            .components
            .active_luau()
            .filter(|_| cfg!(feature = "luau"));
        let wasm = entity
            .components
            .active_wasm()
            .filter(|_| cfg!(feature = "wasm"));
        let Some((id, is_luau)) = script
            .map(|(id, _)| (id, true))
            .or_else(|| wasm.map(|id| (id, false)))
        else {
            continue;
        };
        uses_luau |= is_luau;
        if scripts.contains_key(id.as_str()) {
            continue;
        }
        if directory.is_none() {
            let root = project
                .cooked_asset_root
                .as_deref()
                .context("missing spawned script assets")?;
            directory = Some(RuntimeAssetDir::open(root)?);
        }
        let directory = directory.as_ref().expect("opened script directory");
        let hash = if is_luau {
            blake3::hash(directory.load_script(id)?.as_bytes())
        } else {
            blake3::hash(&directory.load_wasm_plugin(id)?)
        };
        scripts.insert(id.as_str(), hash.to_hex().to_string());
    }
    Ok((scripts, uses_luau))
}
