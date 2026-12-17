use std::collections::BTreeSet;
#[cfg(feature = "luau")]
use std::collections::hash_map::Entry;

use anyhow::Result;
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

impl entity_runtime::ScriptSources {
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
            let source = match self.spawned_luau.entry(id.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(entity_runtime::luau::Source::load(
                    entity_runtime::script_directory(project, &mut self.directory)?,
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
            let source = self.wasm(project, id)?;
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
