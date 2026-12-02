use std::collections::BTreeMap;

use anyhow::{Context, Result};
use zeph_asset::AssetId;
use zeph_input::ActionMap;

use crate::{
    BehaviorGraphSlots, BehaviorStateMachine, EntityScene, GameplayValue, PrefabLibrary, Project,
};

impl EntityScene {
    pub(crate) fn resolve_behavior_graphs(
        &mut self,
        graphs: &BTreeMap<AssetId, BehaviorStateMachine>,
    ) -> Result<()> {
        for entity in &mut self.entities {
            entity
                .components
                .resolve_behavior_graph(graphs)
                .with_context(|| format!("gameplay graph binding on {:?}", entity.id))?;
        }
        Ok(())
    }
}

impl Project {
    pub fn behavior_graphs(&self) -> &BTreeMap<AssetId, BehaviorStateMachine> {
        &self.behavior_graphs
    }

    pub(crate) fn validate_behavior_graphs(&self, actions: &ActionMap) -> Result<()> {
        for (id, graph) in &self.behavior_graphs {
            (|| -> Result<()> {
                crate::behavior_graph::validate_graph_id(id)?;
                BehaviorGraphSlots::of(graph)?;
                graph.validate_actions(actions)
            })()
            .with_context(|| format!("gameplay graph {id}"))?;
        }
        Ok(())
    }

    pub(crate) fn validate_prefab_behavior_machines(
        &self,
        prefabs: &PrefabLibrary,
        actions: &ActionMap,
        defaults: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        let mut has_shared = false;
        for (id, prefab) in prefabs {
            for entity in &prefab.entities {
                has_shared |= entity.components.behavior_graph_binding().is_some();
                (|| -> Result<()> {
                    let mut components = entity.components.clone();
                    components.resolve_behavior_graph(&self.behavior_graphs)?;
                    if let Some(machine) = components.effective_behavior_state_machine() {
                        machine.validate_actions(actions)?;
                        machine.validate_game_defaults(defaults)?;
                    }
                    Ok(())
                })()
                .with_context(|| {
                    format!("gameplay state machine on {:?} in prefab {id:?}", entity.id)
                })?;
            }
        }
        if has_shared {
            crate::prefab::ResolvedPrefabLibrary::new(prefabs)?
                .validate_behavior_graphs(&self.behavior_graphs)?;
        }
        Ok(())
    }
}
