mod clipboard;
mod duplicate;
mod overrides;
mod properties;
mod resolve;
mod scene;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Entity, recipe::RecipeValues};

pub use clipboard::{EntityClipboard, MAX_ENTITY_CLIPBOARD_BYTES};
pub(crate) use duplicate::Placement;
use overrides::same_entity;
pub use overrides::{EntityOverride, TransformOverride};
pub use properties::{PrefabProperty, PrefabPropertyLayer, PropertyOrigin};
pub(crate) use resolve::MAX_NESTING_DEPTH;
pub(crate) use resolve::ResolvedPrefabLibrary;

pub const PREFAB_VERSION: u32 = 1;
pub type PrefabLibrary = BTreeMap<String, PrefabDefinition>;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrefabDefinition {
    pub version: u32,
    pub entities: Vec<Entity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<PrefabPlacement>,
}

impl PartialEq for PrefabDefinition {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.instances == other.instances
            && self.entities.len() == other.entities.len()
            && self
                .entities
                .iter()
                .zip(&other.entities)
                .all(|(left, right)| same_entity(left, right))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrefabPlacement {
    pub anchor: String,
    pub prefab: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrefabInstance {
    pub anchor: String,
    pub prefab: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, EntityOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeProvenance>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeProvenance {
    pub recipe: String,
    pub version: u32,
    pub revision: u32,
    #[serde(deserialize_with = "crate::recipe::deserialize_unique_map")]
    pub parameters: RecipeValues,
    #[serde(
        default,
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub generated: BTreeMap<String, EntityOverride>,
}

impl PrefabInstance {
    pub fn new(anchor: String, prefab: String) -> Self {
        Self {
            anchor,
            prefab,
            overrides: BTreeMap::new(),
            recipe: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PrefabMember {
    pub anchor: String,
    /// Slash-separated nested anchor IDs followed by the source entity ID.
    pub source: String,
    pub base: Entity,
    resolved: Entity,
}

impl PartialEq for PrefabMember {
    fn eq(&self, other: &Self) -> bool {
        self.anchor == other.anchor
            && self.source == other.source
            && same_entity(&self.base, &other.base)
            && same_entity(&self.resolved, &other.resolved)
    }
}

pub fn validate_prefab_library(library: &PrefabLibrary) -> anyhow::Result<()> {
    ResolvedPrefabLibrary::new(library).map(|_| ())
}
