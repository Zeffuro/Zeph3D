use std::{collections::HashSet, mem};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_physics::CollisionLayers;

use crate::{Geometry, Project, Scene};

pub const MAX_COLLISION_LAYERS: usize = u32::BITS as usize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollisionLayer {
    pub id: AssetId,
    pub name: String,
}

impl CollisionLayer {
    pub const MAX_NAME_LEN: usize = 64;

    pub fn valid_name(name: &str) -> bool {
        !name.trim().is_empty()
            && name.chars().count() <= Self::MAX_NAME_LEN
            && !name.chars().any(char::is_control)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColliderFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub membership: Option<Vec<AssetId>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<Vec<AssetId>>,
    #[serde(skip_serializing_if = "is_false")]
    pub sensor: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl ColliderFilter {
    pub(super) fn is_default(&self) -> bool {
        self.membership.is_none() && self.mask.is_none() && !self.sensor
    }

    pub(crate) fn resolve(&self, layers: &[CollisionLayer]) -> Result<CollisionLayers> {
        Ok(CollisionLayers::new(
            layer_mask(self.membership.as_deref(), layers).context("collision membership")?,
            layer_mask(self.mask.as_deref(), layers).context("collision mask")?,
        ))
    }
}

pub(crate) fn layer_mask(ids: Option<&[AssetId]>, layers: &[CollisionLayer]) -> Result<u32> {
    let Some(ids) = ids else { return Ok(u32::MAX) };
    let mut mask = 0;
    for id in ids {
        let index = layers
            .iter()
            .position(|layer| &layer.id == id)
            .with_context(|| format!("unknown collision layer {id}"))?;
        let flag = 1u32
            .checked_shl(index as u32)
            .context("collision layer exceeds the supported bit range")?;
        ensure!(mask & flag == 0, "duplicate collision layer {id}");
        mask |= flag;
    }
    Ok(mask)
}

impl Project {
    pub fn collision_layers(&self) -> &[CollisionLayer] {
        &self.collision_layers
    }

    pub(crate) fn validate_collision_layers(&self, layers: &[CollisionLayer]) -> Result<()> {
        ensure!(
            layers.len() <= MAX_COLLISION_LAYERS,
            "projects support up to {MAX_COLLISION_LAYERS} collision layers"
        );
        let mut ids = HashSet::new();
        for layer in layers {
            ensure!(
                ids.insert(&layer.id),
                "duplicate collision layer {}",
                layer.id
            );
            ensure!(
                CollisionLayer::valid_name(&layer.name),
                "collision layer {} needs a display name of 1 to {} characters",
                layer.id,
                CollisionLayer::MAX_NAME_LEN
            );
        }
        for scene in &self.scenes {
            scene
                .cameras
                .validate_collision_layers(layers)
                .with_context(|| format!("scene {:?}", scene.id))?;
            if let Some(character) = scene
                .entities()
                .and_then(|entities| entities.character.as_ref())
            {
                character
                    .validate_collision_layers(layers)
                    .with_context(|| format!("scene {:?}, character", scene.id))?;
            }
            if let Some(entities) = scene.entities() {
                entities
                    .validate_box_trigger_layers(layers)
                    .with_context(|| format!("scene {:?}", scene.id))?;
            }
            for (index, filter) in (0..)
                .map_while(|body| scene.collider_filter(body))
                .enumerate()
            {
                filter
                    .resolve(layers)
                    .with_context(|| format!("scene {:?}, body {index}", scene.id))?;
            }
        }
        Ok(())
    }
}

impl crate::EntityScene {
    pub(crate) fn box_triggers_3d(
        &self,
    ) -> impl Iterator<Item = (&str, &crate::components::BoxTrigger3d)> {
        self.entities
            .iter()
            .filter_map(|entity| Some((entity.id.as_str(), entity.components.box_trigger_3d()?)))
    }

    pub(crate) fn validate_box_trigger_layers(&self, layers: &[CollisionLayer]) -> Result<()> {
        for (id, trigger) in self.box_triggers_3d() {
            trigger
                .resolve_membership(layers)
                .with_context(|| format!("membership for Box Trigger 3D {id:?}"))?;
        }
        for (id, trigger) in self.bone_triggers_3d() {
            trigger
                .resolve_membership(layers)
                .with_context(|| format!("membership for Bone Trigger 3D {id:?}"))?;
        }
        Ok(())
    }
}

impl Scene {
    pub fn collider_filter(&self, body: usize) -> Option<&ColliderFilter> {
        match &self.geometry {
            Geometry::Physics2d(scene) => Some(&scene.bodies.get(body)?.filter),
            Geometry::Physics3d(scene) => Some(&scene.bodies.get(body)?.filter),
            _ => None,
        }
    }

    pub(crate) fn swap_collider_filter(
        &mut self,
        body: usize,
        filter: ColliderFilter,
    ) -> Result<ColliderFilter> {
        let target = match &mut self.geometry {
            Geometry::Physics2d(scene) => scene.bodies.get_mut(body).map(|body| &mut body.filter),
            Geometry::Physics3d(scene) => scene.bodies.get_mut(body).map(|body| &mut body.filter),
            _ => None,
        };
        Ok(mem::replace(
            target.context("physics body index not found")?,
            filter,
        ))
    }
}
