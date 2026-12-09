use std::collections::{BTreeSet, HashMap, hash_map::Entry};

use anyhow::{Context, Result};
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_gameplay::script_properties::{Instance, ValueRef};
use zeph_scene::prefab_spawn::{ScriptMember, ScriptRecipe};

use crate::{Entity, Project};

use super::super as entity_runtime;

pub(super) fn granted_prefabs(fields: Option<&Instance>) -> Vec<String> {
    fields
        .into_iter()
        .flat_map(Instance::fields)
        .filter_map(|(_, value)| match value {
            ValueRef::Prefab(Some(id)) => Some(id.to_owned()),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Sources {
    directory: Option<RuntimeAssetDir>,
    #[cfg(feature = "luau")]
    luau: HashMap<AssetId, entity_runtime::luau::Source>,
    #[cfg(feature = "wasm")]
    wasm: HashMap<AssetId, entity_runtime::wasm::Source>,
}

impl Sources {
    pub(super) fn new(
        #[cfg(feature = "wasm")] placed_wasm: HashMap<&AssetId, entity_runtime::wasm::Source>,
    ) -> Self {
        Self {
            #[cfg(feature = "wasm")]
            wasm: placed_wasm
                .into_iter()
                .map(|(id, source)| (id.clone(), source))
                .collect(),
            ..Self::default()
        }
    }

    pub(super) fn prepare(
        &mut self,
        project: &Project,
        entity: &Entity,
        node: usize,
        targets: &mut BTreeSet<String>,
    ) -> Result<Option<ScriptMember>> {
        let binding = |recipe, prefabs| ScriptMember {
            node,
            name: entity.name.clone(),
            recipe,
            prefabs,
        };
        #[cfg(feature = "luau")]
        if let Some((id, speed)) = entity.components.active_luau() {
            let source = match self.luau.entry(id.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(entity_runtime::luau::Source::load(
                    directory(project, &mut self.directory)?,
                    id,
                )?),
            };
            let fields = source.properties(entity, id)?;
            record_targets(targets, fields.as_ref());
            let prefabs = granted_prefabs(fields.as_ref());
            let recipe = source.recipe(id, speed, fields)?;
            return Ok(Some(binding(ScriptRecipe::Luau(recipe), prefabs)));
        }
        #[cfg(feature = "wasm")]
        if let Some(id) = entity.components.active_wasm() {
            let source = match self.wasm.entry(id.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(entity_runtime::wasm::Source::load(
                    &project.wasm_modules,
                    directory(project, &mut self.directory)?,
                    id,
                )?),
            };
            let fields = source.properties(entity, id)?;
            record_targets(targets, fields.as_ref());
            let prefabs = granted_prefabs(fields.as_ref());
            let recipe = source.recipe(fields)?;
            return Ok(Some(binding(ScriptRecipe::Wasm(recipe), prefabs)));
        }
        Ok(None)
    }
}

fn record_targets(targets: &mut BTreeSet<String>, fields: Option<&Instance>) {
    targets.extend(fields.into_iter().flat_map(Instance::fields).filter_map(
        |(_, value)| match value {
            ValueRef::Entity(Some(id)) => Some(id.to_owned()),
            _ => None,
        },
    ));
}

fn directory<'a>(
    project: &Project,
    directory: &'a mut Option<RuntimeAssetDir>,
) -> Result<&'a RuntimeAssetDir> {
    if directory.is_none() {
        let root = project
            .cooked_asset_root
            .as_deref()
            .context("attached scripts require a project asset directory")?;
        *directory = Some(RuntimeAssetDir::open(root)?);
    }
    Ok(directory.as_ref().expect("opened script directory"))
}
