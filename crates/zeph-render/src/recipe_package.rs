use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    mem,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    PrefabLibrary, Project, RecipeLibrary, entity_scene::validate_entity_id,
    recipe::deserialize_unique_map,
};

const SCHEMA: u32 = 1;
const API: u32 = 1;
const MAX_BYTES: usize = 256 * 1024;
pub const MAX_RECIPE_PACKAGES: usize = 32;
const MAX_CONTRIBUTIONS: usize = 16;
const CAPABILITIES: &[&str] = &["recipes", "prefabs", "mesh_assets"];

pub type RecipePackagePins = BTreeMap<String, RecipePackagePin>;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipePackage {
    pub(crate) schema: u32,
    pub(crate) api: u32,
    pub(crate) id: String,
    pub(crate) version: u32,
    #[serde(default, deserialize_with = "deserialize_unique_map")]
    pub(crate) dependencies: BTreeMap<String, u32>,
    capabilities: Vec<String>,
    #[serde(default)]
    script_grants: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_unique_map")]
    pub(crate) prefabs: PrefabLibrary,
    #[serde(deserialize_with = "deserialize_unique_map")]
    pub(crate) recipes: RecipeLibrary,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipePackagePin {
    pub version: u32,
    #[serde(default, deserialize_with = "deserialize_unique_map")]
    pub dependencies: BTreeMap<String, u32>,
    fingerprint: String,
    #[serde(default, deserialize_with = "deserialize_unique_map")]
    pub prefabs: BTreeMap<String, String>,
    #[serde(deserialize_with = "deserialize_unique_map")]
    pub recipes: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PackagePlan {
    pub id: String,
    pub version: u32,
    pub installed_version: Option<u32>,
    pub changed: bool,
    pub recipes: Vec<String>,
    pub refreshed: usize,
    pub conflicts: usize,
}

impl RecipePackage {
    pub fn load(path: &Path) -> Result<Self> {
        ensure!(
            fs::metadata(path)
                .with_context(|| format!("inspect package {}", path.display()))?
                .is_file(),
            "package source must be a file"
        );
        let file = File::open(path).with_context(|| format!("open package {}", path.display()))?;
        ensure!(file.metadata()?.is_file(), "package source must be a file");
        Self::read(file).with_context(|| format!("read package {}", path.display()))
    }

    pub fn read(reader: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        reader
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_BYTES,
            "recipe package exceeds {MAX_BYTES} bytes"
        );
        serde_json::from_slice(&bytes).context("parse recipe package manifest")
    }

    pub(crate) fn pin(&self) -> Result<RecipePackagePin> {
        ensure!(
            self.schema == SCHEMA,
            "unsupported recipe package schema {}",
            self.schema
        );
        ensure!(
            self.api == API,
            "unsupported recipe package API {}",
            self.api
        );
        validate_entity_id(&self.id).context("invalid package ID")?;
        ensure!(self.version > 0, "package version must be positive");
        ensure!(
            self.script_grants.is_empty(),
            "script grants denied for a recipe package"
        );
        ensure!(
            self.capabilities.len() <= CAPABILITIES.len(),
            "too many package capabilities"
        );
        let mut seen = BTreeSet::new();
        for capability in &self.capabilities {
            ensure!(
                CAPABILITIES.contains(&capability.as_str()),
                "unsupported capability {capability:?}"
            );
            ensure!(
                seen.insert(capability),
                "duplicate package capability {capability:?}"
            );
        }
        self.require("recipes")?;
        if !self.prefabs.is_empty() {
            self.require("prefabs")?;
        }
        validate_contributions(&self.id, self.prefabs.keys(), self.recipes.keys())?;
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() <= MAX_BYTES,
            "recipe package exceeds {MAX_BYTES} bytes"
        );
        Ok(RecipePackagePin {
            version: self.version,
            dependencies: self.dependencies.clone(),
            fingerprint: blake3::hash(&bytes).to_hex().to_string(),
            prefabs: fingerprints(&self.prefabs)?,
            recipes: fingerprints(&self.recipes)?,
        })
    }

    pub(crate) fn require(&self, capability: &str) -> Result<()> {
        ensure!(
            self.capabilities.iter().any(|entry| entry == capability),
            "missing declared capability {capability:?}"
        );
        Ok(())
    }
}

impl Project {
    pub fn recipe_packages(&self) -> &RecipePackagePins {
        &self.recipe_packages
    }

    pub fn export_manifest(&mut self) -> Result<Option<Vec<u8>>> {
        self.validate_navigation_export()?;
        for scene in &self.scenes {
            if let Some(entities) = scene.entities() {
                entities
                    .validate_runtime_components()
                    .with_context(|| format!("scene {:?}", scene.id))?;
            }
        }
        let editor_states: Vec<_> = self
            .scenes
            .iter_mut()
            .enumerate()
            .filter_map(|(index, scene)| match &mut scene.geometry {
                crate::Geometry::Entities(entities) if !entities.editor_states.is_empty() => {
                    Some((index, mem::take(&mut entities.editor_states)))
                }
                _ => None,
            })
            .collect();
        if self.recipe_packages.is_empty()
            && editor_states.is_empty()
            && !self.scene_documents().is_split()
        {
            return Ok(None);
        }
        let pins = mem::take(&mut self.recipe_packages);
        let result = serde_json::to_vec_pretty(self);
        self.recipe_packages = pins;
        for (index, states) in editor_states {
            let crate::Geometry::Entities(entities) = &mut self.scenes[index].geometry else {
                unreachable!("export retained the entity scene");
            };
            entities.editor_states = states;
        }
        let mut bytes = result?;
        bytes.push(b'\n');
        Ok(Some(bytes))
    }
}

pub(crate) fn fingerprint(item: &impl Serialize) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(item)?)
        .to_hex()
        .to_string())
}

fn fingerprints<T: Serialize>(map: &BTreeMap<String, T>) -> Result<BTreeMap<String, String>> {
    map.iter()
        .map(|(id, item)| Ok((id.clone(), fingerprint(item)?)))
        .collect()
}

fn validate_contributions<'a>(
    id: &str,
    prefabs: impl ExactSizeIterator<Item = &'a String>,
    recipes: impl ExactSizeIterator<Item = &'a String>,
) -> Result<()> {
    ensure!(
        recipes.len() > 0 && prefabs.len() + recipes.len() <= MAX_CONTRIBUTIONS,
        "recipe package needs at least one recipe and supports at most {MAX_CONTRIBUTIONS} contributions"
    );
    let prefix = format!("{id}-");
    for key in prefabs.chain(recipes) {
        validate_entity_id(key)?;
        ensure!(
            key.strip_prefix(&prefix)
                .is_some_and(|suffix| !suffix.is_empty()),
            "contribution {key:?} is outside package {id:?}"
        );
    }
    Ok(())
}

pub(crate) fn validate_pins(
    pins: &RecipePackagePins,
    prefabs: &PrefabLibrary,
    recipes: &RecipeLibrary,
) -> Result<()> {
    ensure!(
        pins.len() <= MAX_RECIPE_PACKAGES,
        "recipe packages are limited to {MAX_RECIPE_PACKAGES}"
    );
    let mut owned_prefabs = BTreeSet::new();
    let mut owned_recipes = BTreeSet::new();
    for (id, pin) in pins {
        validate_entity_id(id)?;
        ensure!(pin.version > 0, "package {id:?} version must be positive");
        validate_contributions(id, pin.prefabs.keys(), pin.recipes.keys())?;
        blake3::Hash::from_hex(&pin.fingerprint).context("invalid package fingerprint")?;
        for (key, hash) in &pin.prefabs {
            ensure!(
                prefabs.contains_key(key) && owned_prefabs.insert(key),
                "missing or doubly owned prefab {key:?}"
            );
            blake3::Hash::from_hex(hash).context("invalid prefab fingerprint")?;
        }
        for (key, hash) in &pin.recipes {
            ensure!(
                recipes.contains_key(key) && owned_recipes.insert(key),
                "missing or doubly owned recipe {key:?}"
            );
            blake3::Hash::from_hex(hash).context("invalid recipe fingerprint")?;
        }
        for (dependency, version) in &pin.dependencies {
            let actual = pins.get(dependency).map(|entry| entry.version);
            ensure!(
                actual == Some(*version),
                "package {id:?} requires {dependency:?} version {version}, found {actual:?}"
            );
        }
    }
    let mut resolved = BTreeSet::new();
    while resolved.len() < pins.len() {
        let before = resolved.len();
        for (id, pin) in pins {
            if pin.dependencies.keys().all(|dep| resolved.contains(dep)) {
                resolved.insert(id);
            }
        }
        ensure!(
            resolved.len() != before,
            "cycle in recipe package dependencies"
        );
    }
    Ok(())
}
