use anyhow::{Context, Result, ensure};

use super::{Extraction, Runtime, ScriptState};
use crate::{EntityId, SpawnedHierarchyNode};

impl Runtime {
    pub fn set_spawn_prefab_member_names(&mut self, key: &str, names: Vec<String>) -> Result<()> {
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .context("no registered spawn prefabs")?;
        let spawns = &mut state.prefab_spawns;
        let index = *spawns.keys.get(key).context("unknown spawn prefab")?;
        let template = &mut spawns.templates[index];
        ensure!(
            names.len() == template.nodes.len(),
            "invalid prefab name count"
        );
        template.member_names = names;
        if spawns
            .live
            .values()
            .any(|instance| instance.template == index)
        {
            spawns.hierarchy_revision += 1;
        }
        Ok(())
    }

    pub fn spawned_hierarchy_revision(&self) -> u64 {
        self.resources
            .get::<ScriptState>()
            .map_or(0, |state| state.prefab_spawns.hierarchy_revision)
    }

    pub fn spawned_visual_pointer_address(&self, entity: EntityId) -> Option<(u64, u32)> {
        let state = self.resources.get::<ScriptState>()?;
        let extraction = self.resources.get::<Extraction>()?;
        let index = *extraction.indices.get(&entity)?;
        if extraction.nodes[index].visual.is_none() && !self.is_visible_pointer_area(entity) {
            return None;
        }
        state.prefab_spawns.live.values().find_map(|instance| {
            let first = *extraction.indices.get(&instance.root)?;
            let member = index.checked_sub(first)?;
            if member < instance.cost.nodes {
                Some((instance.number, u32::try_from(member).ok()?))
            } else {
                None
            }
        })
    }

    pub fn spawned_visual_pointer_entity(&self, instance: u64, member: u32) -> Option<EntityId> {
        let state = self.resources.get::<ScriptState>()?;
        let extraction = self.resources.get::<Extraction>()?;
        let instance = state
            .prefab_spawns
            .live
            .values()
            .find(|live| live.number == instance)?;
        let member = usize::try_from(member).ok()?;
        if member >= instance.cost.nodes {
            return None;
        }
        let first = *extraction.indices.get(&instance.root)?;
        let node = extraction.nodes.get(first + member)?;
        (node.visual.is_some() || self.is_visible_pointer_area(node.entity)).then_some(node.entity)
    }

    pub fn visit_spawned_hierarchy(&self, mut visit: impl FnMut(SpawnedHierarchyNode<'_>)) {
        let Some(state) = self.resources.get::<ScriptState>() else {
            return;
        };
        let Some(extraction) = self.resources.get::<Extraction>() else {
            return;
        };
        let spawns = &state.prefab_spawns;
        for instance in spawns.live.values() {
            let template = &spawns.templates[instance.template];
            let first = extraction.indices[&instance.root];
            // Prefab members occupy one contiguous range until branch retirement.
            let nodes = &extraction.nodes[first..first + instance.cost.nodes];
            for (index, node) in nodes.iter().enumerate() {
                let fallback = if index == 0 {
                    template.key.as_str()
                } else {
                    "Member"
                };
                visit(SpawnedHierarchyNode {
                    entity: node.entity,
                    parent: node.parent.map(|parent| extraction.nodes[parent].entity),
                    instance: instance.number,
                    name: template
                        .member_names
                        .get(index)
                        .map_or(fallback, String::as_str),
                    source: &template.key,
                });
            }
        }
    }
}
