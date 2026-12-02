use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use super::{CharacterSettings, FootPlacementSettings};
use crate::{Entity, EntityScene};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FootPlacementBinding {
    pub visual: String,
    pub joints: FootPlacementSettings,
}

impl CharacterSettings {
    pub fn resolved_foot_placement(&self) -> Option<(&str, &FootPlacementSettings)> {
        if let Some(binding) = &self.foot_placement {
            return Some((&binding.visual, &binding.joints));
        }
        let locomotion = self.locomotion.as_deref()?;
        Some((&locomotion.visual, locomotion.foot_placement.as_deref()?))
    }

    pub fn set_foot_placement(&mut self, value: Option<Box<FootPlacementBinding>>) {
        if let Some(locomotion) = &mut self.locomotion {
            locomotion.foot_placement = None;
        }
        self.foot_placement = value;
    }

    pub(crate) fn foot_placement_asset<'a>(
        &'a self,
        scene: &'a EntityScene,
    ) -> Result<Option<&'a AssetId>> {
        let Some((visual, _)) = self.resolved_foot_placement() else {
            return Ok(None);
        };
        let asset = scene
            .foot_placement_visual_candidates(&self.actor)
            .find(|entity| entity.id == visual)
            .and_then(Entity::skin_id)
            .with_context(|| {
                format!(
                    "Foot Placement visual {visual:?} must be a skinned visual owned by the Character Controller. Reassign or disable Foot Placement before changing the visual or its parent"
                )
            })?;
        Ok(Some(asset))
    }
}

impl EntityScene {
    pub fn foot_placement_visual_candidates<'a>(
        &'a self,
        actor: &'a str,
    ) -> impl Iterator<Item = &'a Entity> {
        let locomotion_visual = self
            .character
            .as_ref()
            .filter(|controller| controller.actor == actor)
            .and_then(|controller| controller.locomotion.as_deref())
            .map(|locomotion| locomotion.visual.as_str());
        self.skinned_character_branch(actor, move |entity| {
            Some(entity.id.as_str()) != locomotion_visual
        })
    }

    pub(crate) fn skinned_character_branch<'a>(
        &'a self,
        actor: &'a str,
        check_motor_owner: impl Fn(&Entity) -> bool + 'a,
    ) -> impl Iterator<Item = &'a Entity> {
        let mut parents = None;
        self.entities.iter().filter(move |entity| {
            if entity.skin_id().is_none()
                || entity.components.shared_visual_override().is_some()
                || entity.components.shared_visual_source().is_some()
            {
                return false;
            }
            let parents = parents.get_or_insert_with(|| {
                self.entities
                    .iter()
                    .map(|entity| (entity.id.as_str(), entity))
                    .collect::<HashMap<_, _>>()
            });
            let check_motor_owner = check_motor_owner(entity);
            let mut current = Some(*entity);
            for _ in 0..parents.len() {
                let Some(ancestor) = current else {
                    return false;
                };
                if ancestor.id == actor {
                    return true;
                }
                if check_motor_owner && ancestor.components.character_motor_3d().is_some() {
                    return false;
                }
                current = ancestor
                    .parent
                    .as_deref()
                    .and_then(|id| parents.get(id))
                    .copied();
            }
            false
        })
    }
}
