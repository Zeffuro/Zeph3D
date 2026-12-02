use std::{borrow::Cow, collections::BTreeMap, mem::discriminant};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_gameplay::{GameplayValue, valid_gameplay_reference};
use zeph_input::ActionMap;

use crate::{
    AnimationCondition, AnimationStateMachine, Entity, EntityScene, PrefabLibrary, Project,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationGraphBinding {
    pub graph: AssetId,
    #[serde(deserialize_with = "crate::recipe::deserialize_unique_map")]
    pub clips: BTreeMap<String, String>,
    #[serde(
        default,
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub variables: BTreeMap<String, String>,
}

impl AnimationGraphBinding {
    pub(crate) fn validate(&self) -> Result<()> {
        validate_graph_id(&self.graph)?;
        for (slot, clip) in &self.clips {
            ensure!(
                crate::animation_machine::valid_clip_name(slot)
                    && crate::animation_machine::valid_clip_name(clip),
                "animation graph clip mapping {slot:?} to {clip:?} needs valid names"
            );
        }
        for (variable, target) in &self.variables {
            ensure!(
                valid_gameplay_reference(variable.as_bytes())
                    && valid_gameplay_reference(target.as_bytes()),
                "animation graph variable mapping {variable:?} to {target:?} needs valid references"
            );
        }
        Ok(())
    }

    fn resolve(&self, definition: &AnimationStateMachine) -> Result<AnimationStateMachine> {
        let mut machine = definition.clone();
        for state in &mut machine.states {
            state.clip = self
                .clips
                .get(&state.clip)
                .with_context(|| format!("unmapped animation clip slot {:?}", state.clip))?
                .clone();
        }
        for transition in &mut machine.transitions {
            for condition in std::iter::once(&mut transition.when).chain(&mut transition.also) {
                if let AnimationCondition::Equals { variable, .. } = condition
                    && let Some(target) = self.variables.get(variable)
                {
                    variable.clone_from(target);
                }
            }
        }
        Ok(machine)
    }
}

impl Project {
    pub fn animation_graphs(&self) -> &BTreeMap<AssetId, AnimationStateMachine> {
        &self.animation_graphs
    }

    pub fn resolve_animation_graph(
        &self,
        binding: &AnimationGraphBinding,
    ) -> Result<AnimationStateMachine> {
        binding.validate()?;
        let graph = self
            .animation_graphs
            .get(&binding.graph)
            .with_context(|| format!("missing animation graph asset {}", binding.graph))?;
        binding.resolve(graph)
    }

    pub fn animation_machine<'a>(
        &'a self,
        entity: &'a Entity,
    ) -> Result<Option<Cow<'a, AnimationStateMachine>>> {
        if let Some(binding) = entity.components.animation_graph_binding() {
            let machine = self
                .resolve_animation_graph(binding)
                .with_context(|| format!("animation graph {} on {:?}", binding.graph, entity.id))?;
            return Ok(Some(Cow::Owned(machine)));
        }
        Ok(entity
            .components
            .animation_state_machine()
            .map(Cow::Borrowed))
    }

    pub(crate) fn validate_animation_graphs(&self) -> Result<()> {
        for (id, graph) in &self.animation_graphs {
            (|| -> Result<()> {
                validate_graph_id(id)?;
                graph.validate()?;
                let mut variable_types = BTreeMap::new();
                for (variable, value) in graph.value_references() {
                    let value_type = discriminant(value);
                    ensure!(
                        variable_types
                            .insert(variable, value_type)
                            .is_none_or(|old| old == value_type),
                        "animation graph variable {variable:?} has operands of different types"
                    );
                }
                Ok(())
            })()
            .with_context(|| format!("animation graph {id}"))?;
        }
        self.validate_animation_graph_actions(self.input_map())
    }

    pub(crate) fn validate_animation_graph_actions(&self, actions: &ActionMap) -> Result<()> {
        for (id, graph) in &self.animation_graphs {
            graph
                .validate_actions(actions)
                .with_context(|| format!("animation graph {id}"))?;
        }
        Ok(())
    }

    pub(crate) fn validate_scene_animation_machines(
        &self,
        scene: &EntityScene,
        actions: &ActionMap,
        values: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        for entity in &scene.entities {
            self.validate_animation_machine(entity, actions, |machine| {
                machine.validate_values(values)
            })?;
        }
        Ok(())
    }

    pub(crate) fn validate_prefab_animation_machines(
        &self,
        prefabs: &PrefabLibrary,
        actions: &ActionMap,
        defaults: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        for (id, prefab) in prefabs {
            for entity in &prefab.entities {
                self.validate_animation_machine(entity, actions, |machine| {
                    machine.validate_game_defaults(defaults)
                })
                .with_context(|| format!("prefab {id:?}"))?;
            }
        }
        Ok(())
    }

    fn validate_animation_machine(
        &self,
        entity: &Entity,
        actions: &ActionMap,
        validate_values: impl FnOnce(&AnimationStateMachine) -> Result<()>,
    ) -> Result<()> {
        let Some(machine) = self.animation_machine(entity)? else {
            return Ok(());
        };
        machine
            .validate_actions(actions)
            .and_then(|()| validate_values(&machine))
            .and_then(|()| entity.validate_sprite_machine(&machine))
            .with_context(|| format!("animation state machine on {:?}", entity.id))
    }
}

fn validate_graph_id(id: &AssetId) -> Result<()> {
    ensure!(
        id.as_str().starts_with("animation-graph/"),
        "animation graph asset ID {id} must start with animation-graph/"
    );
    Ok(())
}
