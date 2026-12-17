use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use zeph_ecs::World;

use crate::{
    EntityId, Runtime,
    native_properties::NativeProperties,
    script_state::{ScriptFault, ScriptState},
};

pub enum ScriptRecipe {
    #[cfg(feature = "luau")]
    Luau(crate::SpawnedLuauRecipe),
    #[cfg(feature = "wasm")]
    Wasm(crate::SpawnedWasmRecipe),
}

pub struct ScriptMember {
    pub node: usize,
    pub name: String,
    pub recipe: ScriptRecipe,
    pub prefabs: Vec<String>,
}

#[derive(Default)]
pub struct ScriptRecipes {
    pub members: Vec<ScriptMember>,
    pub references: HashMap<String, (usize, bool)>,
    pub transform_writable: Vec<usize>,
}

impl ScriptRecipes {
    pub(super) fn count(&self) -> [usize; 2] {
        let mut counts = [0, 0];
        for member in &self.members {
            match member.recipe {
                #[cfg(feature = "luau")]
                ScriptRecipe::Luau(_) => counts[0] += 1,
                #[cfg(feature = "wasm")]
                ScriptRecipe::Wasm(_) => counts[1] += 1,
            }
        }
        counts
    }

    pub(super) fn validate(&self, nodes: usize) -> Result<()> {
        let mut occupied = HashSet::new();
        for script in &self.members {
            ensure!(
                script.node < nodes && occupied.insert(script.node),
                "invalid or repeated prefab script member"
            );
        }
        ensure!(
            self.references.values().all(|(node, _)| *node < nodes),
            "invalid prefab script reference member"
        );
        ensure!(
            self.transform_writable.iter().all(|&node| node < nodes),
            "invalid prefab runtime transform member"
        );
        Ok(())
    }

    pub(super) fn prepare(&self, runtime: &mut Runtime) -> Result<()> {
        for script in &self.members {
            match &script.recipe {
                #[cfg(feature = "luau")]
                ScriptRecipe::Luau(recipe) => runtime.prepare_spawned_luau(recipe)?,
                #[cfg(feature = "wasm")]
                ScriptRecipe::Wasm(recipe) => runtime.prepare_spawned_wasm(recipe)?,
            }
        }
        Ok(())
    }
}

enum Attachment {
    #[cfg(feature = "luau")]
    Luau(Box<crate::entity_luau::Attachment>),
    #[cfg(feature = "wasm")]
    Wasm(crate::entity_wasm::Attachment),
}

pub(super) struct StagedScript<'a> {
    pub(super) entity: EntityId,
    pub(super) prefabs: Vec<usize>,
    name: &'a str,
    attachment: Attachment,
}

#[derive(Default)]
pub(crate) struct ScriptNames {
    names: HashMap<EntityId, String>,
    next: u64,
    #[cfg(feature = "luau")]
    retired_luau: RetiredFaults,
    #[cfg(feature = "wasm")]
    retired_wasm: RetiredFaults,
}

#[derive(Default)]
struct RetiredFaults(Vec<(String, Arc<ScriptFault>)>);

impl RetiredFaults {
    fn record(&mut self, name: &str, fault: Option<Arc<ScriptFault>>) {
        if let Some(fault) = fault
            && fault.message.get().is_some()
        {
            self.0.push((name.to_owned(), fault));
        }
    }

    fn details(&self) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        self.0.iter().filter_map(|(name, fault)| {
            Some((
                name.as_str(),
                fault.message.get()?.as_str(),
                fault.source.as_deref(),
            ))
        })
    }
}

impl ScriptNames {
    pub(crate) fn clear_retired_faults(&mut self) {
        #[cfg(feature = "luau")]
        self.retired_luau.0.clear();
        #[cfg(feature = "wasm")]
        self.retired_wasm.0.clear();
    }

    pub(super) fn contains(&self, entity: EntityId) -> bool {
        self.names.contains_key(&entity)
    }
}

pub(crate) struct ScriptOwners<'a> {
    pub native: &'a NativeProperties,
    pub names: &'a mut ScriptNames,
    #[cfg(feature = "luau")]
    pub luau: &'a mut crate::entity_luau::EntityLuau,
    #[cfg(feature = "wasm")]
    pub wasm: &'a mut crate::entity_wasm::EntityWasm,
}

pub(super) struct ScriptLists<'a> {
    #[cfg(feature = "wasm")]
    catalog: Option<&'a zeph_gameplay::GameplayCatalog>,
    #[cfg(feature = "luau")]
    luau: &'a mut Vec<crate::entity_luau::Attachment>,
    #[cfg(feature = "wasm")]
    wasm: &'a mut Vec<crate::entity_wasm::Attachment>,
}

impl<'a> ScriptLists<'a> {
    pub(super) fn from_state(
        state: &'a mut ScriptState,
    ) -> (
        Self,
        &'a mut super::SpawnState,
        &'a mut crate::raycasts::RuntimeEntityState,
        &'a mut crate::script_state::ScriptOutlines,
    ) {
        (
            Self {
                #[cfg(feature = "wasm")]
                catalog: state.catalog.as_ref(),
                #[cfg(feature = "luau")]
                luau: &mut state.luau,
                #[cfg(feature = "wasm")]
                wasm: &mut state.wasm,
            },
            &mut state.prefab_spawns,
            &mut state.runtime_entities,
            &mut state.outlines,
        )
    }

    pub(super) fn stage<'recipe>(
        &self,
        recipes: &'recipe ScriptRecipes,
        entities: &[EntityId],
        keys: &HashMap<String, usize>,
        native: Option<(&crate::native_properties::NativeGroups, &World)>,
        prepared: (&mut super::PreparedLuau, usize),
    ) -> Result<Vec<StagedScript<'recipe>>> {
        let resolve = |name: &str| {
            let (node, movable) = *recipes.references.get(name)?;
            Some((entities[node], movable))
        };
        recipes
            .members
            .iter()
            .enumerate()
            .map(|(member_index, member)| {
                #[cfg(not(feature = "luau"))]
                let _ = (&prepared, member_index);
                let entity = entities[member.node];
                let attachment = match &member.recipe {
                    #[cfg(feature = "luau")]
                    ScriptRecipe::Luau(recipe) => {
                        match prepared.0.take((prepared.1, member_index)) {
                            Some(script) => script
                                .and_then(|script| recipe.bind(entity, native, resolve, script)),
                            None => recipe.stage(entity, native, resolve),
                        }
                        .map(|attachment| Attachment::Luau(Box::new(attachment)))
                    }
                    #[cfg(feature = "wasm")]
                    ScriptRecipe::Wasm(recipe) => recipe
                        .stage(entity, self.catalog, native, resolve)
                        .map(Attachment::Wasm),
                }
                .with_context(|| {
                    format!("start script on spawned prefab member {:?}", member.name)
                })?;
                let prefabs = member
                    .prefabs
                    .iter()
                    .map(|key| {
                        keys.get(key)
                            .copied()
                            .with_context(|| format!("unknown spawn prefab {key:?}"))
                    })
                    .collect::<Result<_>>()?;
                Ok(StagedScript {
                    entity,
                    attachment,
                    prefabs,
                    name: &member.name,
                })
            })
            .collect()
    }

    pub(super) fn install(&mut self, script: StagedScript<'_>, owners: &mut ScriptOwners<'_>) {
        match script.attachment {
            #[cfg(feature = "luau")]
            Attachment::Luau(attachment) => owners.luau.install_spawned(self.luau, *attachment),
            #[cfg(feature = "wasm")]
            Attachment::Wasm(attachment) => owners.wasm.install_spawned(self.wasm, attachment),
        }
        let serial = owners.names.next;
        owners.names.next += 1;
        owners.names.names.insert(
            script.entity,
            format!("{} (spawn {})", script.name, serial + 1),
        );
    }

    pub(super) fn retire(&mut self, entity: EntityId, owners: &mut ScriptOwners<'_>) {
        let Some(name) = owners.names.names.remove(&entity) else {
            return;
        };
        #[cfg(feature = "luau")]
        owners
            .names
            .retired_luau
            .record(&name, owners.luau.remove_spawned(self.luau, entity));
        #[cfg(feature = "wasm")]
        owners
            .names
            .retired_wasm
            .record(&name, owners.wasm.remove_spawned(self.wasm, entity));
    }
}

impl Runtime {
    #[cfg(feature = "luau")]
    pub fn retired_luau_fault_details(&self) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        self.spawned_script_names.retired_luau.details()
    }

    #[cfg(feature = "wasm")]
    pub fn retired_wasm_fault_details(&self) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        self.spawned_script_names.retired_wasm.details()
    }

    pub fn spawned_script_name(&self, entity: EntityId) -> Option<&str> {
        self.spawned_script_names
            .names
            .get(&entity)
            .map(String::as_str)
    }
}
