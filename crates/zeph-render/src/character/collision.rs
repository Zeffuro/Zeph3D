use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use super::{ALL_COLLIDERS, CharacterCollider, CharacterSettings};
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

    pub(crate) fn resolve_box_membership(
        &self,
        collider: &CharacterCollider,
        layers: &[CollisionLayer],
    ) -> Result<u32> {
        self.resolve_membership(collider.membership.as_deref(), layers)
            .with_context(|| format!("collider {:?} membership", collider.entity))
    }

    pub(crate) fn resolve_terrain_membership(&self, layers: &[CollisionLayer]) -> Result<u32> {
        self.resolve_membership(self.collision.terrain.as_deref(), layers)
            .context("terrain membership")
    }

    fn resolve_membership(
        &self,
        ids: Option<&[AssetId]>,
        layers: &[CollisionLayer],
    ) -> Result<u32> {
        match ids {
            Some(ids) => layer_mask(Some(ids), layers),
            // Previously all unmanaged character geometry belonged to the first bit.
            None if self.collision.motor.is_none()
                && self.motor.collision_mask != ALL_COLLIDERS =>
            {
                Ok(1)
            }
            None => Ok(ALL_COLLIDERS),
        }
    }

    pub(super) fn resolve_collision_layers(
        &self,
        layers: &[CollisionLayer],
    ) -> Result<ResolvedCollisionLayers> {
        let collision = &self.collision;
        let stored_mask = self.motor.collision_mask;
        Ok(ResolvedCollisionLayers {
            motor: match &collision.motor {
                Some(ids) => layer_mask(Some(ids), layers).context("character motor mask")?,
                None => stored_mask,
            },
            camera: layer_mask(collision.camera.as_deref(), layers)
                .context("character camera mask")?,
            terrain: self.resolve_terrain_membership(layers)?,
            triggers: layer_mask(collision.triggers.as_deref(), layers)
                .context("character trigger mask")?,
            boxes: self
                .colliders
                .iter()
                .map(|collider| self.resolve_box_membership(collider, layers))
                .collect::<Result<_>>()?,
        })
    }
}
