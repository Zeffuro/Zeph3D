use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use super::{ALL_COLLIDERS, CharacterSettings};
use crate::{CollisionLayer, scene_physics::layer_mask};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterCollisionSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motor: Option<Vec<AssetId>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<Vec<AssetId>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terrain: Option<Vec<AssetId>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triggers: Option<Vec<AssetId>>,
}

impl CharacterCollisionSettings {
    pub(super) fn is_default(&self) -> bool {
        self.motor.is_none()
            && self.camera.is_none()
            && self.terrain.is_none()
            && self.triggers.is_none()
    }
}

pub(super) struct ResolvedCollisionLayers {
    pub motor: u32,
    pub camera: u32,
    pub terrain: u32,
    pub triggers: u32,
    pub boxes: Vec<u32>,
}

impl CharacterSettings {
    pub(crate) fn validate_collision_layers(&self, layers: &[CollisionLayer]) -> Result<()> {
        self.resolve_collision_layers(layers).map(drop)
    }

    pub(super) fn resolve_collision_layers(
        &self,
        layers: &[CollisionLayer],
    ) -> Result<ResolvedCollisionLayers> {
        let collision = &self.collision;
        let stored_mask = self.motor.collision_mask;
        // Previously all unmanaged character geometry belonged to the first bit.
        let default_membership = if collision.motor.is_none() && stored_mask != ALL_COLLIDERS {
            1
        } else {
            ALL_COLLIDERS
        };
        let membership = |ids: Option<&[AssetId]>| match ids {
            Some(ids) => layer_mask(Some(ids), layers),
            None => Ok(default_membership),
        };
        Ok(ResolvedCollisionLayers {
            motor: match &collision.motor {
                Some(ids) => layer_mask(Some(ids), layers).context("character motor mask")?,
                None => stored_mask,
            },
            camera: layer_mask(collision.camera.as_deref(), layers)
                .context("character camera mask")?,
            terrain: membership(collision.terrain.as_deref()).context("terrain membership")?,
            triggers: layer_mask(collision.triggers.as_deref(), layers)
                .context("character trigger mask")?,
            boxes: self
                .colliders
                .iter()
                .map(|collider| {
                    membership(collider.membership.as_deref())
                        .with_context(|| format!("collider {:?} membership", collider.entity))
                })
                .collect::<Result<_>>()?,
        })
    }
}
