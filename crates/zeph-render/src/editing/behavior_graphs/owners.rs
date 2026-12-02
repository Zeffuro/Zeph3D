use std::{collections::BTreeMap, fmt};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use crate::{
    BehaviorGraphBinding, CharacterTriggerPhase, Entity, EntityOverride, EntityScene,
    PrefabLibrary, Project, components::BEHAVIOR_STATE_MACHINE_ID, prefab::ResolvedPrefabLibrary,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BehaviorGraphOwner {
    SceneEntity {
        scene: String,
        entity: String,
    },
    PrefabEntity {
        prefab: String,
        entity: String,
    },
    SceneOverride {
        scene: String,
        anchor: String,
        source: String,
    },
    RecipeGenerated {
        scene: String,
        anchor: String,
        source: String,
    },
}

impl fmt::Display for BehaviorGraphOwner {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SceneEntity { scene, entity } => write!(out, "scene {scene:?} entity {entity:?}"),
            Self::PrefabEntity { prefab, entity } => {
                write!(out, "prefab {prefab:?} entity {entity:?}")
            }
            Self::SceneOverride {
                scene,
                anchor,
                source,
            } => {
                write!(
                    out,
                    "scene {scene:?} instance {anchor:?} member {source:?} override"
                )
            }
            Self::RecipeGenerated {
                scene,
                anchor,
                source,
            } => {
                write!(
                    out,
                    "scene {scene:?} instance {anchor:?} member {source:?} recipe provenance"
                )
            }
        }
    }
}

impl Project {
    pub fn behavior_graph_bindings(
        &self,
        id: &AssetId,
    ) -> BTreeMap<BehaviorGraphOwner, BehaviorGraphBinding> {
        let mut owners = BTreeMap::new();
        for scene in &self.scenes {
            let Some(entities) = scene.entities() else {
                continue;
            };
            for entity in &entities.entities {
                if entities.prefab_member(&entity.id).is_none()
                    && let Some(binding) = matching(id, entity.components.behavior_graph_binding())
                {
                    owners.insert(
                        BehaviorGraphOwner::SceneEntity {
                            scene: scene.id.clone(),
                            entity: entity.id.clone(),
                        },
                        binding.clone(),
                    );
                }
            }
            for instance in &entities.prefab_instances {
                for (source, patch) in &instance.overrides {
                    if let Some(binding) = matching(id, binding_in_override(patch)) {
                        owners.insert(
                            BehaviorGraphOwner::SceneOverride {
                                scene: scene.id.clone(),
                                anchor: instance.anchor.clone(),
                                source: source.clone(),
                            },
                            binding.clone(),
                        );
                    }
                }
                if let Some(recipe) = &instance.recipe {
                    for (source, patch) in &recipe.generated {
                        if let Some(binding) = matching(id, binding_in_override(patch)) {
                            owners.insert(
                                BehaviorGraphOwner::RecipeGenerated {
                                    scene: scene.id.clone(),
                                    anchor: instance.anchor.clone(),
                                    source: source.clone(),
                                },
                                binding.clone(),
                            );
                        }
                    }
                }
            }
        }
        for (prefab, definition) in &self.prefabs {
            for entity in &definition.entities {
                if let Some(binding) = matching(id, entity.components.behavior_graph_binding()) {
                    owners.insert(
                        BehaviorGraphOwner::PrefabEntity {
                            prefab: prefab.clone(),
                            entity: entity.id.clone(),
                        },
                        binding.clone(),
                    );
                }
            }
        }
        owners
    }

    pub fn behavior_graph_prefab_sensors(
        &self,
        prefab: &str,
        phases: &[CharacterTriggerPhase],
    ) -> Result<Vec<(String, String)>> {
        let resolved = ResolvedPrefabLibrary::new(&self.prefabs)?;
        let entities = resolved.entities(prefab)?;
        if phases.contains(&CharacterTriggerPhase::Interacted) {
            return Ok(Vec::new());
        }
        Ok(entities
            .iter()
            .filter(|entity| {
                entity
                    .components
                    .collider_2d()
                    .is_some_and(|collider| collider.sensor)
            })
            .map(|entity| (entity.id.clone(), entity.name.clone()))
            .collect())
    }
}

fn matching<'a>(
    id: &AssetId,
    binding: Option<&'a BehaviorGraphBinding>,
) -> Option<&'a BehaviorGraphBinding> {
    binding.filter(|binding| &binding.graph == id)
}

fn binding_in_override(patch: &EntityOverride) -> Option<&BehaviorGraphBinding> {
    patch
        .components
        .get(BEHAVIOR_STATE_MACHINE_ID)?
        .as_ref()?
        .behavior_graph_binding()
}

#[derive(Default)]
pub(super) struct BindingEdits {
    pub(super) prefabs: Option<PrefabLibrary>,
    pub(super) scenes: BTreeMap<usize, EntityScene>,
}

impl BindingEdits {
    pub(super) fn set(
        &mut self,
        project: &Project,
        owner: &BehaviorGraphOwner,
        binding: &BehaviorGraphBinding,
    ) -> Result<()> {
        let missing = || format!("missing gameplay graph binding on {owner}");
        match owner {
            BehaviorGraphOwner::SceneEntity { scene, entity } => {
                let draft = self.scene(project, scene)?;
                replace_entity_binding(&mut draft.entities, entity, binding).with_context(missing)
            }
            BehaviorGraphOwner::PrefabEntity { prefab, entity } => {
                let prefabs = self.prefabs.get_or_insert_with(|| project.prefabs.clone());
                let entities = &mut prefabs.get_mut(prefab).with_context(missing)?.entities;
                replace_entity_binding(entities, entity, binding).with_context(missing)
            }
            BehaviorGraphOwner::SceneOverride {
                scene,
                anchor,
                source,
            }
            | BehaviorGraphOwner::RecipeGenerated {
                scene,
                anchor,
                source,
            } => {
                let draft = self.scene(project, scene)?;
                let instance = draft
                    .prefab_instances
                    .iter_mut()
                    .find(|instance| &instance.anchor == anchor)
                    .with_context(missing)?;
                let patches = if matches!(owner, BehaviorGraphOwner::RecipeGenerated { .. }) {
                    &mut instance.recipe.as_mut().with_context(missing)?.generated
                } else {
                    &mut instance.overrides
                };
                let record = patches
                    .get_mut(source)
                    .and_then(|patch| patch.components.get_mut(BEHAVIOR_STATE_MACHINE_ID))
                    .and_then(Option::as_mut)
                    .with_context(missing)?;
                *record = record.with_behavior_graph_binding(binding)?;
                Ok(())
            }
        }
    }

    fn scene(&mut self, project: &Project, scene: &str) -> Result<&mut EntityScene> {
        let (index, source) = super::super::prefabs::authored(project, scene)?;
        Ok(self.scenes.entry(index).or_insert_with(|| source.clone()))
    }
}

fn replace_entity_binding(
    entities: &mut [Entity],
    entity: &str,
    binding: &BehaviorGraphBinding,
) -> Result<()> {
    let components = &mut entities
        .iter_mut()
        .find(|row| row.id == entity)
        .context("missing entity")?
        .components;
    let record = components
        .get(BEHAVIOR_STATE_MACHINE_ID)
        .context("missing Gameplay State Machine component")?;
    let replacement = record.with_behavior_graph_binding(binding)?;
    components.replace(BEHAVIOR_STATE_MACHINE_ID, Some(replacement));
    Ok(())
}
