use std::collections::HashSet;

use anyhow::Result;

use crate::{
    CharacterFacing, EntityScene,
    components::{LUAU_SCRIPT_ID, WASM_SCRIPT_ID},
    script_properties::split_override_key,
};

impl EntityScene {
    pub(crate) fn changing_mesh_bases<'a>(
        &'a self,
        script_owners: impl IntoIterator<Item = &'a str>,
    ) -> Result<HashSet<&'a str>> {
        let mut branches = self.script_reference_targets();
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if !branches.is_empty() {
            let locked = self.locked_reference_transforms()?;
            branches.retain(|id| !locked.contains(id));
        }
        branches.extend(script_owners);
        if let Some(character) = &self.character
            && character.resolved_facing() == CharacterFacing::Movement
        {
            branches.insert(character.actor.as_str());
        }
        if !branches.is_empty()
            || self
                .entities
                .iter()
                .any(crate::physics_3d::has_dynamic_body)
        {
            let (order, parents) = self.layout()?;
            for index in order {
                let entity = &self.entities[index];
                if crate::physics_3d::has_dynamic_body(entity)
                    || parents[index]
                        .is_some_and(|p| branches.contains(self.entities[p].id.as_str()))
                {
                    branches.insert(entity.id.as_str());
                }
            }
        }
        Ok(branches)
    }

    pub(crate) fn script_reference_targets(&self) -> HashSet<&str> {
        let mut targets = HashSet::new();
        for entity in &self.entities {
            let components = &entity.components;
            let luau = components
                .active_luau()
                .filter(|_| cfg!(feature = "luau"))
                .map(|(asset, _)| (LUAU_SCRIPT_ID, asset));
            let wasm = components
                .active_wasm()
                .filter(|_| cfg!(feature = "wasm"))
                .map(|asset| (WASM_SCRIPT_ID, asset));
            for (id, asset) in luau.into_iter().chain(wasm) {
                for (field, value) in components.get(id).expect("active script").fields() {
                    if split_override_key(field).is_some_and(|(source, _)| source == asset.as_str())
                        && value["type"] == "entity"
                        && let Some(target) = value["value"].as_str()
                    {
                        targets.insert(target);
                    }
                }
            }
        }
        targets
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn locked_reference_transforms(&self) -> Result<HashSet<&str>> {
        let mut locked = self.physics_owned_transforms()?;
        for entity in &self.entities {
            let components = &entity.components;
            if components.active_luau().is_some()
                || components.active_wasm().is_some()
                || components
                    .effective_behavior_state_machine()
                    .is_some_and(crate::BehaviorStateMachine::owns_motion)
            {
                locked.insert(&entity.id);
            }
        }
        Ok(locked)
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn physics_owned_transforms(&self) -> Result<HashSet<&str>> {
        let (order, parents) = self.layout()?;
        let mut locked: HashSet<_> = self
            .scene_movement_drivers()
            .chain(self.scene_legacy_colliders())
            .collect();
        for i in order.into_iter().rev() {
            let entity = &self.entities[i];
            let id = entity.id.as_str();
            let c = &entity.components;
            if locked.contains(id)
                || c.has_box_collider_3d()
                || c.box_trigger_3d().is_some()
                || c.rigid_body_3d().is_some()
                || c.character_motor_3d().is_some()
                || c.collider_2d().is_some()
                || c.rigid_body_2d().is_some()
                || c.character_body_2d().is_some()
                || c.game_components().next().is_some()
            {
                locked.insert(id);
                if let Some(parent) = parents[i] {
                    locked.insert(&self.entities[parent].id);
                }
            }
        }
        Ok(locked)
    }
}
