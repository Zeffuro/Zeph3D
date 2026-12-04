use anyhow::{Result, ensure};

use super::split_override_key;
use crate::{
    Entity, PrefabLibrary,
    components::{LUAU_SCRIPT_ID, WASM_SCRIPT_ID},
};

pub(crate) fn prefab_references(entity: &Entity) -> impl Iterator<Item = (&str, &str)> {
    [LUAU_SCRIPT_ID, WASM_SCRIPT_ID]
        .into_iter()
        .filter_map(|id| entity.components.get(id))
        .filter(|record| record.descriptor().is_some())
        .flat_map(|record| record.fields().iter())
        .filter_map(|(key, value)| {
            if split_override_key(key).is_some() && value["type"] == "prefab" {
                return Some((key.as_str(), value["value"].as_str()?));
            }
            None
        })
}

pub(crate) fn validate_prefab_references(
    entities: &[Entity],
    prefabs: &PrefabLibrary,
) -> Result<()> {
    for entity in entities {
        for (field, prefab) in prefab_references(entity) {
            ensure!(
                prefabs.contains_key(prefab),
                "entity {:?} property {field:?} references unknown prefab {prefab:?}",
                entity.id,
            );
        }
    }
    Ok(())
}
