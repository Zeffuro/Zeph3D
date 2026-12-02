use std::{
    collections::{BTreeMap, BTreeSet, HashSet, btree_map::Entry},
    fmt,
    marker::PhantomData,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, MapAccess, Visitor},
};
use zeph_asset::AssetId;

use crate::{
    Entity, EntityOverride, PrefabLibrary, Project,
    editing::{EntityAxis, EntityTransformField},
    entity_scene::{valid_entity_name, validate_entity_id},
    prefab::ResolvedPrefabLibrary,
};

#[cfg(test)]
mod tests;

pub const RECIPE_VERSION: u32 = 1;
pub type RecipeLibrary = BTreeMap<String, RecipeDefinition>;
pub type RecipeValues = BTreeMap<String, RecipeValue>;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeDefinition {
    pub version: u32,
    pub revision: u32,
    pub title: String,
    pub prefab: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<AssetId>,
    #[serde(
        default,
        deserialize_with = "deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub parameters: BTreeMap<String, RecipeParameter>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum RecipeValue {
    Number(f32),
    Text(String),
}

impl PartialEq for RecipeValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.to_bits() == b.to_bits(),
            (Self::Text(a), Self::Text(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeParameter {
    Number {
        default: f32,
        min: f32,
        max: f32,
        targets: Vec<RecipeNumberTarget>,
    },
    Text {
        default: String,
        targets: Vec<RecipeTextTarget>,
    },
}

impl PartialEq for RecipeParameter {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Number {
                    default,
                    min,
                    max,
                    targets,
                },
                Self::Number {
                    default: other_default,
                    min: other_min,
                    max: other_max,
                    targets: other_targets,
                },
            ) => {
                [default, min, max].map(|value| value.to_bits())
                    == [other_default, other_min, other_max].map(|value| value.to_bits())
                    && targets == other_targets
            }
            (
                Self::Text { default, targets },
                Self::Text {
                    default: other_default,
                    targets: other_targets,
                },
            ) => default == other_default && targets == other_targets,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "field", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeNumberTarget {
    Translation { member: String, axis: EntityAxis },
    RotationDegrees { member: String, axis: EntityAxis },
    Scale { member: String, axis: EntityAxis },
    UniformScale { member: String },
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "field", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeTextTarget {
    Name { member: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecipeInspection {
    pub recipe: String,
    pub prefab: String,
    pub revision: u32,
    pub requires: Vec<String>,
    pub missing_modules: Vec<String>,
    pub missing_prefabs: Vec<String>,
    pub assets: Vec<AssetId>,
    pub missing_assets: Vec<AssetId>,
    pub missing_members: Vec<String>,
    pub usable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecipeExpansion {
    pub prefab: String,
    pub revision: u32,
    pub title: String,
    pub assets: Vec<AssetId>,
    pub parameters: RecipeValues,
    pub overrides: BTreeMap<String, EntityOverride>,
}

impl Project {
    pub fn recipes(&self) -> &RecipeLibrary {
        &self.recipes
    }

    pub fn inspect_recipe(&self, id: &str) -> Result<RecipeInspection> {
        let resolved = ResolvedPrefabLibrary::new(&self.prefabs)?;
        self.recipe_catalog(&resolved).inspect(id)
    }

    pub fn expand_recipe(&self, id: &str, values: &RecipeValues) -> Result<RecipeExpansion> {
        let resolved = ResolvedPrefabLibrary::new(&self.prefabs)?;
        self.recipe_catalog(&resolved).expand(id, values)
    }

    pub(crate) fn recipe_catalog<'a>(
        &'a self,
        resolved: &'a ResolvedPrefabLibrary,
    ) -> RecipeCatalog<'a> {
        RecipeCatalog {
            recipes: &self.recipes,
            prefabs: &self.prefabs,
            mesh_ids: &self.manifest_mesh_ids,
            animation_ids: &self.manifest_animation_ids,
            resolved,
        }
    }
}

pub(crate) struct RecipeCatalog<'a> {
    pub recipes: &'a RecipeLibrary,
    pub prefabs: &'a PrefabLibrary,
    pub mesh_ids: &'a HashSet<AssetId>,
    pub animation_ids: &'a HashSet<AssetId>,
    pub resolved: &'a ResolvedPrefabLibrary,
}

impl RecipeCatalog<'_> {
    pub fn inspect(&self, id: &str) -> Result<RecipeInspection> {
        let recipe = self
            .recipes
            .get(id)
            .with_context(|| format!("unknown recipe {id:?}"))?;
        let missing_modules: Vec<_> = recipe
            .requires
            .iter()
            .filter(|&module| !matches!(module.as_str(), "engine.entities" | "engine.prefabs"))
            .cloned()
            .collect();
        let mut assets: BTreeSet<_> = recipe.assets.iter().cloned().collect();
        let mut missing_members = Vec::new();
        let mut missing_prefabs = Vec::new();
        if self.prefabs.contains_key(&recipe.prefab) {
            let entities = self.resolved.entities(&recipe.prefab)?;
            let sources: BTreeSet<_> = entities.iter().map(|entity| entity.id.as_str()).collect();
            let targets: BTreeSet<_> = recipe
                .parameters
                .values()
                .flat_map(RecipeParameter::members)
                .collect();
            missing_members = targets
                .difference(&sources)
                .map(|id| (*id).into())
                .collect();
            assets.extend(entities.iter().flat_map(Entity::mesh_ids).cloned());
            assets.extend(entities.iter().filter_map(Entity::skin_id).cloned());
        } else {
            missing_prefabs.push(recipe.prefab.clone());
        }
        let missing_assets: Vec<_> = assets
            .iter()
            .filter(|&asset| !self.mesh_ids.contains(asset) && !self.animation_ids.contains(asset))
            .cloned()
            .collect();
        let usable = missing_modules.is_empty()
            && missing_prefabs.is_empty()
            && missing_assets.is_empty()
            && missing_members.is_empty();
        Ok(RecipeInspection {
            recipe: id.into(),
            prefab: recipe.prefab.clone(),
            revision: recipe.revision,
            requires: recipe.requires.clone(),
            missing_modules,
            missing_prefabs,
            assets: assets.into_iter().collect(),
            missing_assets,
            missing_members,
            usable,
        })
    }

    pub fn expand(&self, id: &str, values: &RecipeValues) -> Result<RecipeExpansion> {
        let inspection = self.inspect(id)?;
        if !inspection.usable {
            let mut issues = Vec::new();
            for (kind, entries) in [
                ("missing modules", inspection.missing_modules),
                ("missing prefabs", inspection.missing_prefabs),
                ("missing members", inspection.missing_members),
                (
                    "missing assets",
                    inspection
                        .missing_assets
                        .into_iter()
                        .map(String::from)
                        .collect(),
                ),
            ] {
                if !entries.is_empty() {
                    issues.push(format!("{kind}: {}", entries.join(", ")));
                }
            }
            bail!("recipe {id:?} is unavailable ({})", issues.join("; "));
        }
        let recipe = &self.recipes[id];
        for parameter in values.keys() {
            ensure!(
                recipe.parameters.contains_key(parameter),
                "unknown parameter {parameter:?} for recipe {id:?}"
            );
        }
        let mut parameters = RecipeValues::new();
        let mut overrides = BTreeMap::new();
        for (name, parameter) in &recipe.parameters {
            let value = values
                .get(name)
                .cloned()
                .unwrap_or_else(|| parameter.default_value());
            parameter
                .write_overrides(&value, &mut overrides)
                .with_context(|| format!("recipe {id:?} parameter {name:?}"))?;
            parameters.insert(name.clone(), value);
        }
        Ok(RecipeExpansion {
            prefab: recipe.prefab.clone(),
            revision: recipe.revision,
            title: recipe.title.clone(),
            assets: inspection.assets,
            parameters,
            overrides,
        })
    }
}

impl RecipeParameter {
    pub fn default_value(&self) -> RecipeValue {
        match self {
            Self::Number { default, .. } => RecipeValue::Number(*default),
            Self::Text { default, .. } => RecipeValue::Text(default.clone()),
        }
    }

    fn members(&self) -> impl Iterator<Item = &str> {
        let (numbers, texts) = match self {
            Self::Number { targets, .. } => (targets.as_slice(), [].as_slice()),
            Self::Text { targets, .. } => ([].as_slice(), targets.as_slice()),
        };
        numbers.iter().map(|target| target.lanes().0).chain(
            texts
                .iter()
                .map(|RecipeTextTarget::Name { member }| member.as_str()),
        )
    }

    fn write_overrides(
        &self,
        value: &RecipeValue,
        overrides: &mut BTreeMap<String, EntityOverride>,
    ) -> Result<()> {
        match (self, value) {
            (
                Self::Number {
                    min, max, targets, ..
                },
                RecipeValue::Number(value),
            ) => {
                ensure!(
                    value.is_finite() && (min..=max).contains(&value),
                    "expected a finite number in {min}..={max}"
                );
                for target in targets {
                    let (member, field, axes) = target.lanes();
                    let transform = &mut overrides.entry(member.into()).or_default().transform;
                    let lane_values = match field {
                        EntityTransformField::Translation => &mut transform.translation,
                        EntityTransformField::RotationDegrees => &mut transform.rotation_degrees,
                        EntityTransformField::Scale => &mut transform.scale,
                    };
                    for axis in axes {
                        lane_values[axis.index()] = Some(*value);
                    }
                }
            }
            (Self::Text { targets, .. }, RecipeValue::Text(value)) => {
                ensure!(
                    valid_entity_name(value),
                    "expected an entity name of up to 120 characters"
                );
                for RecipeTextTarget::Name { member } in targets {
                    overrides.entry(member.clone()).or_default().name = Some(value.clone());
                }
            }
            (Self::Number { .. }, _) => bail!("expected a number"),
            (Self::Text { .. }, _) => bail!("expected text"),
        }
        Ok(())
    }
}

impl RecipeNumberTarget {
    fn lanes(&self) -> (&str, EntityTransformField, &[EntityAxis]) {
        use EntityTransformField::{RotationDegrees, Scale, Translation};
        match self {
            Self::Translation { member, axis } => (member, Translation, std::slice::from_ref(axis)),
            Self::RotationDegrees { member, axis } => {
                (member, RotationDegrees, std::slice::from_ref(axis))
            }
            Self::Scale { member, axis } => (member, Scale, std::slice::from_ref(axis)),
            Self::UniformScale { member } => (member, Scale, &EntityAxis::ALL),
        }
    }
}

pub fn validate_recipe_library(library: &RecipeLibrary) -> Result<()> {
    for (id, recipe) in library {
        validate_entity_id(id).with_context(|| format!("invalid recipe ID {id:?}"))?;
        validate_recipe(recipe).with_context(|| format!("recipe {id:?}"))?;
    }
    Ok(())
}

fn validate_recipe(recipe: &RecipeDefinition) -> Result<()> {
    ensure!(
        recipe.version == RECIPE_VERSION,
        "unsupported recipe version {}",
        recipe.version
    );
    ensure!(recipe.revision > 0, "recipe revision must be positive");
    ensure!(valid_entity_name(&recipe.title), "invalid recipe title");
    validate_entity_id(&recipe.prefab).context("invalid recipe prefab reference")?;
    let mut modules = BTreeSet::new();
    for module in &recipe.requires {
        for part in module.split('.') {
            validate_entity_id(part)
                .with_context(|| format!("invalid required module {module:?}"))?;
        }
        ensure!(
            modules.insert(module),
            "duplicate required module {module:?}"
        );
    }
    let assets: BTreeSet<_> = recipe.assets.iter().collect();
    ensure!(
        assets.len() == recipe.assets.len(),
        "duplicate required mesh asset"
    );
    let mut used_lanes = BTreeSet::new();
    for (name, parameter) in &recipe.parameters {
        validate_entity_id(name).with_context(|| format!("invalid recipe parameter {name:?}"))?;
        let mut members = parameter.members().peekable();
        ensure!(
            members.peek().is_some(),
            "parameter {name:?} has no targets"
        );
        for member in members {
            for part in member.split('/') {
                validate_entity_id(part).with_context(|| {
                    format!("invalid member path {member:?} for parameter {name:?}")
                })?;
            }
        }
        match parameter {
            RecipeParameter::Number {
                default,
                min,
                max,
                targets,
            } => {
                ensure!(
                    min.is_finite() && max.is_finite() && (min..=max).contains(&default),
                    "invalid numeric bounds or default for parameter {name:?}"
                );
                for target in targets {
                    let (member, field, axes) = target.lanes();
                    ensure!(
                        field != EntityTransformField::Scale || *min > 0.0,
                        "scale parameter {name:?} must have a positive minimum"
                    );
                    for axis in axes {
                        ensure!(
                            used_lanes.insert((member, Some((field as usize, axis.index())))),
                            "duplicate recipe target {member:?} {field:?} {axis:?}"
                        );
                    }
                }
            }
            RecipeParameter::Text { default, targets } => {
                ensure!(
                    valid_entity_name(default),
                    "invalid name default for parameter {name:?}"
                );
                for RecipeTextTarget::Name { member } in targets {
                    ensure!(
                        used_lanes.insert((member, None)),
                        "duplicate recipe name target {member:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn deserialize_unique_map<'de, D, K, V>(
    deserializer: D,
) -> Result<BTreeMap<K, V>, D::Error>
where
    D: Deserializer<'de>,
    K: Ord + fmt::Debug + Deserialize<'de>,
    V: Deserialize<'de>,
{
    struct UniqueMap<K, V>(PhantomData<(K, V)>);

    impl<'de, K, V> Visitor<'de> for UniqueMap<K, V>
    where
        K: Ord + fmt::Debug + Deserialize<'de>,
        V: Deserialize<'de>,
    {
        type Value = BTreeMap<K, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map with unique keys")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut map = BTreeMap::new();
            while let Some((key, value)) = access.next_entry()? {
                match map.entry(key) {
                    Entry::Vacant(slot) => {
                        slot.insert(value);
                    }
                    Entry::Occupied(slot) => {
                        return Err(A::Error::custom(format!("duplicate key {:?}", slot.key())));
                    }
                }
            }
            Ok(map)
        }
    }

    deserializer.deserialize_map(UniqueMap(PhantomData))
}
