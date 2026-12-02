use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use crate::{
    Entity, EntityEditorState, EntityScene, ParticleEmitterSettings, Project, TriggerConnection,
    components::{ANIMATION_STATE_MACHINE_ID, BEHAVIOR_STATE_MACHINE_ID, ComponentSet},
    recipe::deserialize_unique_map,
};

use super::{PrefabInstance, ResolvedPrefabLibrary, duplicate::Placement};

#[cfg(test)]
mod behavior_tests;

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
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_unique_map"
    )]
    sensor_connections: BTreeMap<String, Vec<TriggerConnection>>,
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
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_unique_map"
    )]
    animation_graphs: BTreeMap<AssetId, String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_unique_map"
    )]
    behavior_graphs: BTreeMap<AssetId, String>,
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
        let mut dependencies = Dependencies::collect(project, &prefab_instances)?;
        dependencies.collect_graphs(
            project,
            selected
                .indices
                .iter()
                .map(|&index| &source.entities[index]),
            &prefab_instances,
        )?;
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
            sensor_connections: source
                .sensor_connections
                .iter()
                .filter(|(id, _)| selected.ids.contains(id.as_str()))
                .map(|(id, connections)| (id.clone(), connections.clone()))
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
        let mut dependencies = Dependencies::collect(project, &self.prefab_instances)?;
        ensure!(
            dependencies.prefabs == self.dependencies.prefabs
                && dependencies.recipes == self.dependencies.recipes,
            "The destination has different prefab or recipe definitions from the clipboard"
        );
        let library = (!self.prefab_instances.is_empty())
            .then(|| ResolvedPrefabLibrary::new(&project.prefabs))
            .transpose()?;
        let mut source = EntityScene {
            entities: self.entities,
            prefab_instances: self.prefab_instances,
            particle_emitters: self.particle_emitters,
            sensor_connections: self.sensor_connections,
            ..Default::default()
        };
        if let Some(library) = &library {
            source.resolve_prefabs_with(library)?;
        } else {
            source.validate()?;
        }
        dependencies.collect_graphs(project, source.entities.iter(), &source.prefab_instances)?;
        ensure!(
            dependencies.animation_graphs == self.dependencies.animation_graphs,
            "The destination has different animation graph definitions from the clipboard"
        );
        ensure!(
            dependencies.behavior_graphs == self.dependencies.behavior_graphs,
            "The destination has different gameplay graph definitions from the clipboard"
        );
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
                && self.sensor_connections.len() <= MAX_CLIPBOARD_ENTITIES
                && self.editor_states.len() <= MAX_CLIPBOARD_ENTITIES
                && self.dependencies.prefabs.len() <= MAX_CLIPBOARD_ENTITIES
                && self.dependencies.recipes.len() <= MAX_CLIPBOARD_ENTITIES
                && self.dependencies.animation_graphs.len() <= crate::MAX_SCENE_ENTITIES
                && self.dependencies.behavior_graphs.len() <= crate::MAX_SCENE_ENTITIES,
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

    fn collect_graphs<'a>(
        &mut self,
        project: &Project,
        entities: impl Iterator<Item = &'a Entity>,
        instances: &[PrefabInstance],
    ) -> Result<()> {
        let mut ids = GraphIds::default();
        for entity in entities {
            ids.collect(&entity.components);
        }
        let mut pending = self.prefabs.keys().map(String::as_str).collect::<Vec<_>>();
        pending.extend(self.recipes.keys().filter_map(|id| {
            project
                .recipes()
                .get(id)
                .map(|recipe| recipe.prefab.as_str())
        }));
        let mut visited = HashSet::new();
        while let Some(id) = pending.pop() {
            if visited.insert(id)
                && let Some(prefab) = project.prefabs.get(id)
            {
                for entity in &prefab.entities {
                    ids.collect(&entity.components);
                }
                pending.extend(prefab.instances.iter().map(|item| item.prefab.as_str()));
            }
        }
        let mut components = ComponentSet::default();
        for recipe in instances
            .iter()
            .filter_map(|instance| instance.recipe.as_ref())
        {
            for overrides in recipe.generated.values() {
                for id in [ANIMATION_STATE_MACHINE_ID, BEHAVIOR_STATE_MACHINE_ID] {
                    components.replace(id, overrides.components.get(id).cloned().flatten());
                }
                ids.collect(&components);
            }
        }
        self.animation_graphs =
            graph_fingerprints(ids.animation, project.animation_graphs(), "animation")?;
        self.behavior_graphs =
            graph_fingerprints(ids.behavior, project.behavior_graphs(), "gameplay")?;
        Ok(())
    }
}

#[derive(Default)]
struct GraphIds {
    animation: BTreeSet<AssetId>,
    behavior: BTreeSet<AssetId>,
}

impl GraphIds {
    fn collect(&mut self, components: &ComponentSet) {
        if let Some(binding) = components.animation_graph_binding() {
            self.animation.insert(binding.graph.clone());
        }
        if let Some(binding) = components.behavior_graph_binding() {
            self.behavior.insert(binding.graph.clone());
        }
    }
}

fn graph_fingerprints(
    ids: BTreeSet<AssetId>,
    definitions: &BTreeMap<AssetId, impl Serialize>,
    kind: &str,
) -> Result<BTreeMap<AssetId, String>> {
    ids.into_iter()
        .map(|id| {
            let graph = definitions
                .get(&id)
                .with_context(|| format!("The destination is missing {kind} graph {id}"))?;
            Ok((id, fingerprint(graph)?))
        })
        .collect()
}

fn fingerprint(data: &impl Serialize) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(data)?)
        .to_hex()
        .to_string())
}

#[cfg(test)]
#[test]
fn shared_animation_graph_clipboard_checks_effective_and_raw_dependencies() -> Result<()> {
    use serde_json::json;

    let id = |suffix: &str| format!("animation-graph/{suffix}");
    let component = |suffix| {
        json!({
            "type":ANIMATION_STATE_MACHINE_ID, "version":1,
            "fields":{"graph":id(suffix), "clips":{"Idle":"Stand"}}
        })
    };
    let entity = |name, suffix| {
        json!({
            "id":name, "name":name, "visual":{"type":"skinned","asset":"anim/skin"},
            "components":[component(suffix)]
        })
    };
    let override_for =
        |suffix| json!({"components":{(ANIMATION_STATE_MACHINE_ID):component(suffix)}});
    let names = ["direct", "raw", "override", "recipe", "generated"];
    let animation_graphs = names
        .into_iter()
        .map(|name| {
            (
                id(name),
                json!({
                    "initial":"Watch", "states":[{"name":"Watch", "clip":"Idle", "looping":true}]
                }),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let manifest = json!({
        "version":1, "title":"Clipboard Graphs", "default_scene":"main",
        "animation_graphs":animation_graphs,
        "prefabs":{
            "outer":{"version":1, "entities":[{"id":"nested","name":"Nested"}],
                     "instances":[{"anchor":"nested","prefab":"inner"}]},
            "inner":{"version":1, "entities":[entity("rig","raw")]},
            "recipe-target":{"version":1, "entities":[entity("rig","recipe")]}
        },
        "recipes":{"blueprint":{"version":1, "revision":1, "title":"Blueprint", "prefab":"recipe-target"}},
        "scenes":[{
            "id":"main", "title":"Main", "background":[0,0,0],
            "geometry":{"type":"entities", "entities":[entity("direct","direct"), {"id":"anchor","name":"Anchor"}],
                "prefab_instances":[{
                    "anchor":"anchor", "prefab":"outer", "overrides":{"nested/rig":override_for("override")},
                    "recipe":{
                        "recipe":"blueprint", "version":1, "revision":1, "parameters":{},
                        "generated":{"nested/rig":override_for("generated")}
                    }
                }]
            }
        }]
    });
    let mut project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let source = project.scenes[0].entities().unwrap();
    let copy = EntityClipboard::capture(&project, source, &["anchor".into(), "direct".into()])?;
    assert_eq!(copy.dependencies.animation_graphs.len(), names.len());
    let copy = EntityClipboard::from_text(&copy.to_text()?)?;
    let mut draft = EntityScene::default();
    copy.clone().insert(&project, &mut draft, None)?;
    assert_eq!(draft.entities.len(), source.entities.len());

    let before = draft.clone();
    for name in names {
        let id = AssetId::parse(id(name))?;
        let graph = project.animation_graphs.get_mut(&id).unwrap();
        let original = graph.clone();
        graph.initial = "Standby".into();
        graph.states[0].name = "Standby".into();
        let error = copy.clone().insert(&project, &mut draft, None).unwrap_err();
        assert!(
            format!("{error:#}").contains("different animation graph"),
            "{error:#}"
        );
        assert_eq!(draft, before);
        project.animation_graphs.insert(id, original);
    }

    let mut legacy = copy.clone();
    legacy.dependencies.animation_graphs.clear();
    let text = legacy.to_text()?;
    assert!(!text.contains("\"animation_graphs\""));
    let legacy = EntityClipboard::from_text(&text)?;
    assert!(legacy.insert(&project, &mut draft, None).is_err());
    assert_eq!(draft, before);

    project
        .animation_graphs
        .remove(&AssetId::parse(id("direct"))?);
    let error = copy.insert(&project, &mut draft, None).unwrap_err();
    assert!(
        format!("{error:#}").contains("missing animation graph animation-graph/direct"),
        "{error:#}"
    );
    assert_eq!(draft, before);
    Ok(())
}
