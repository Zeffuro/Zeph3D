use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    Entity, EntityEditorState, EntityScene, ParticleEmitterSettings, Project,
    recipe::deserialize_unique_map,
};

use super::{PrefabInstance, ResolvedPrefabLibrary, duplicate::Placement};

pub const MAX_ENTITY_CLIPBOARD_BYTES: usize = 384 * 1024;
const MAX_CLIPBOARD_ENTITIES: usize = 128;
const VERSION: u32 = 1;
const HEADER: &str = "Zeph3D entity clipboard\n";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntityClipboard {
    version: u32,
    entities: Vec<Entity>,
    prefab_instances: Vec<PrefabInstance>,
    dependencies: Dependencies,
    #[serde(deserialize_with = "deserialize_unique_map")]
    particle_emitters: BTreeMap<String, ParticleEmitterSettings>,
    #[serde(deserialize_with = "deserialize_unique_map")]
    editor_states: BTreeMap<String, EntityEditorState>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Dependencies {
    #[serde(deserialize_with = "deserialize_unique_map")]
    prefabs: BTreeMap<String, String>,
    #[serde(deserialize_with = "deserialize_unique_map")]
    recipes: BTreeMap<String, Option<String>>,
}

impl EntityClipboard {
    pub fn to_text(&self) -> Result<String> {
        let json = serde_json::to_string(self)?;
        ensure!(
            json.len() <= MAX_ENTITY_CLIPBOARD_BYTES,
            "Entity clipboard is too large"
        );
        Ok(format!("{HEADER}{json}"))
    }

    pub fn from_text(text: &str) -> Result<Self> {
        let json = text
            .strip_prefix(HEADER)
            .context("Clipboard has no Zeph3D entities")?;
        ensure!(
            json.len() <= MAX_ENTITY_CLIPBOARD_BYTES,
            "Entity clipboard is too large"
        );
        let data: Self = serde_json::from_str(json).context("Invalid entity clipboard")?;
        data.validate_envelope()?;
        Ok(data)
    }

    pub(crate) fn capture(project: &Project, source: &EntityScene, ids: &[String]) -> Result<Self> {
        let selected = source.select_subtrees(ids)?;
        source.validate_reference_subset(&selected.ids)?;
        let entities = selected
            .indices
            .iter()
            .filter_map(|&index| {
                let entity = &source.entities[index];
                if source
                    .prefab_member(&entity.id)
                    .is_some_and(|row| selected.ids.contains(row.anchor.as_str()))
                {
                    return None;
                }
                let mut clone = entity.clone();
                if clone
                    .parent
                    .as_deref()
                    .is_some_and(|parent| !selected.ids.contains(parent))
                {
                    clone.parent = None;
                }
                Some(clone)
            })
            .collect();
        let prefab_instances: Vec<_> = source
            .prefab_instances
            .iter()
            .filter(|instance| selected.ids.contains(instance.anchor.as_str()))
            .cloned()
            .collect();
        let dependencies = Dependencies::collect(project, &prefab_instances)?;
        let data = Self {
            version: VERSION,
            entities,
            prefab_instances,
            dependencies,
            particle_emitters: source
                .particle_emitters
                .iter()
                .filter(|(id, _)| selected.ids.contains(id.as_str()))
                .map(|(id, emitter)| (id.clone(), *emitter))
                .collect(),
            editor_states: source
                .editor_states
                .iter()
                .filter(|(id, _)| selected.ids.contains(id.as_str()))
                .map(|(id, state)| (id.clone(), *state))
                .collect(),
        };
        data.validate_envelope()?;
        ensure!(
            serde_json::to_vec(&data)?.len() <= MAX_ENTITY_CLIPBOARD_BYTES,
            "Entity clipboard is too large"
        );
        Ok(data)
    }

    pub(crate) fn insert(
        self,
        project: &Project,
        draft: &mut EntityScene,
        parent: Option<&str>,
    ) -> Result<()> {
        self.validate_envelope()?;
        ensure!(
            Dependencies::collect(project, &self.prefab_instances)? == self.dependencies,
            "The destination has different prefab or recipe definitions from the clipboard"
        );
        let library = (!self.prefab_instances.is_empty())
            .then(|| ResolvedPrefabLibrary::new(&project.prefabs))
            .transpose()?;
        let mut source = EntityScene {
            entities: self.entities,
            prefab_instances: self.prefab_instances,
            particle_emitters: self.particle_emitters,
            ..Default::default()
        };
        if let Some(library) = &library {
            source.resolve_prefabs_with(library)?;
        } else {
            source.validate()?;
        }
        let known: HashSet<_> = source
            .entities
            .iter()
            .map(|entity| entity.id.as_str())
            .collect();
        ensure!(
            self.editor_states
                .keys()
                .all(|id| known.contains(id.as_str())),
            "The clipboard contains flags for an unknown entity"
        );
        source.editor_states = self.editor_states;
        source.retain_editor_states();
        draft.insert_subtrees(
            &source,
            &source.ordered()?,
            Placement::Under(parent),
            library.as_ref(),
        )
    }

    fn validate_envelope(&self) -> Result<()> {
        ensure!(
            self.version == VERSION,
            "Unsupported entity clipboard version {}",
            self.version
        );
        ensure!(
            !self.entities.is_empty()
                && self.entities.len() <= MAX_CLIPBOARD_ENTITIES
                && self.prefab_instances.len() <= self.entities.len()
                && self.particle_emitters.len() <= MAX_CLIPBOARD_ENTITIES
                && self.editor_states.len() <= MAX_CLIPBOARD_ENTITIES
                && self.dependencies.prefabs.len() <= MAX_CLIPBOARD_ENTITIES
                && self.dependencies.recipes.len() <= MAX_CLIPBOARD_ENTITIES,
            "Invalid entity clipboard limits"
        );
        Ok(())
    }
}

impl Dependencies {
    fn collect(project: &Project, instances: &[PrefabInstance]) -> Result<Self> {
        let mut result = Self::default();
        let mut pending = Vec::new();
        for instance in instances {
            pending.push(instance.prefab.as_str());
            if let Some(recipe) = &instance.recipe
                && !result.recipes.contains_key(&recipe.recipe)
            {
                let fingerprint = project
                    .recipes()
                    .get(&recipe.recipe)
                    .map(fingerprint)
                    .transpose()?;
                result.recipes.insert(recipe.recipe.clone(), fingerprint);
            }
        }
        while let Some(id) = pending.pop() {
            if result.prefabs.contains_key(id) {
                continue;
            }
            let definition = project
                .prefabs
                .get(id)
                .with_context(|| format!("The destination is missing prefab {id:?}"))?;
            result
                .prefabs
                .insert(id.to_owned(), fingerprint(definition)?);
            pending.extend(definition.instances.iter().map(|item| item.prefab.as_str()));
        }
        Ok(result)
    }
}

fn fingerprint(data: &impl Serialize) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(data)?)
        .to_hex()
        .to_string())
}
