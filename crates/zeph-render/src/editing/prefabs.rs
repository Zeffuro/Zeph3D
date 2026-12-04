use std::{collections::HashSet, mem};

use anyhow::{Context, Result, ensure};

use crate::{
    Entity, EntityScene, Geometry, PREFAB_VERSION, PrefabDefinition, PrefabInstance, PrefabLibrary,
    Project, prefab::ResolvedPrefabLibrary, project_meshes::PendingEntityAssets,
};

use super::{Change, EditCommand, EditSession, entities};

impl EditSession {
    pub fn prefab_for_placement(
        &self,
        scene: &str,
        targets: &[String],
    ) -> Result<PrefabDefinition> {
        let (_, scene) = authored(self.project(), scene)?;
        let mut prefab = capture(scene, targets)?;
        let mut roots = prefab
            .entities
            .iter_mut()
            .filter(|entity| entity.parent.is_none());
        if let Some(root) = roots.next()
            && roots.next().is_none()
        {
            root.transform.translation = [0.0; 3];
        }
        Ok(prefab)
    }
}

pub(super) fn apply(project: &mut Project, command: EditCommand) -> Result<Change> {
    match command {
        EditCommand::CapturePrefab {
            scene,
            prefab,
            entities,
        } => {
            ensure!(
                !project.prefabs.contains_key(&prefab),
                "Prefab {prefab:?} already exists"
            );
            let (_, source) = authored(project, &scene)?;
            let definition = capture(source, &entities)?;
            define(project, prefab, definition)
        }
        EditCommand::DefinePrefab { prefab, definition } => define(project, prefab, definition),
        EditCommand::InstantiatePrefab {
            scene,
            prefab,
            instance,
            parent,
            transform,
        } => {
            ensure!(
                project.prefabs.contains_key(&prefab),
                "Unknown prefab {prefab:?}"
            );
            let (index, source) = authored(project, &scene)?;
            let mut draft = source.clone();
            draft.entities.push(Entity {
                id: instance.clone(),
                name: prefab.clone(),
                parent,
                transform,
                visual: None,
                components: Default::default(),
            });
            draft
                .prefab_instances
                .push(PrefabInstance::new(instance, prefab));
            draft.resolve_prefabs(&project.prefabs)?;
            entities::replace(project, index, draft)
        }
        EditCommand::RevertPrefabOverrides {
            scene,
            instance,
            entity,
        } => {
            let (index, source) = authored(project, &scene)?;
            let key = entity
                .as_deref()
                .map(|entity| {
                    source
                        .prefab_member(entity)
                        .filter(|member| member.anchor == instance)
                        .with_context(|| {
                            format!("Entity {entity:?} is outside instance {instance:?}")
                        })
                        .map(|member| member.source.clone())
                })
                .transpose()?;
            let mut draft = source.clone();
            let overrides = &mut instance_mut(&mut draft, &instance)?.overrides;
            if let Some(key) = key {
                overrides.remove(&key);
            } else {
                overrides.clear();
            }
            draft.resolve_prefabs(&project.prefabs)?;
            entities::replace(project, index, draft)
        }
        EditCommand::ApplyPrefabOverrides { scene, instance } => {
            let (index, source) = authored(project, &scene)?;
            let mut draft = source.clone();
            let instance = instance_mut(&mut draft, &instance)?;
            let mut library = project.prefabs.clone();
            let definition = library
                .get_mut(&instance.prefab)
                .context("Unknown prefab")?;
            for (key, mut value) in mem::take(&mut instance.overrides) {
                for reference in value
                    .components
                    .values()
                    .flatten()
                    .flat_map(|record| record.entity_references())
                {
                    let target = reference.target;
                    ensure!(
                        source
                            .prefab_member(target)
                            .is_some_and(|member| member.anchor == instance.anchor),
                        "{reference} {target:?} is outside instance {:?}. Clear it before applying overrides.",
                        instance.anchor
                    );
                }
                value.remap_entity_references(|reference| {
                    source
                        .prefab_member(reference)
                        .map(|member| member.source.clone())
                })?;
                let entity = definition.entities.iter_mut().find(|entity| entity.id == key)
                    .with_context(|| format!("Override {key:?} belongs to a nested prefab. Apply it in its source definition."))?;
                value.apply_to(entity)?;
                if let Some(recipe) = &mut instance.recipe
                    && let Some(generated) = recipe.generated.get_mut(&key)
                {
                    generated.clear_fields_from(&value);
                    if generated.is_empty() {
                        recipe.generated.remove(&key);
                    }
                }
            }
            replace_library(project, library, Some((index, draft)))
        }
        EditCommand::DetachPrefab { scene, instance } => {
            let (index, source) = authored(project, &scene)?;
            let mut draft = source.clone();
            draft.detach_prefab(&instance)?;
            entities::replace(project, index, draft)
        }
        _ => unreachable!("expected a prefab edit"),
    }
}

pub(super) fn authored<'a>(project: &'a Project, scene: &str) -> Result<(usize, &'a EntityScene)> {
    let index = project.scene_index(Some(scene))?;
    let definition = project.scenes[index]
        .entities()
        .with_context(|| format!("scene {scene:?} has no authored entities"))?;
    Ok((index, definition))
}

fn instance_mut<'a>(scene: &'a mut EntityScene, id: &str) -> Result<&'a mut PrefabInstance> {
    scene
        .prefab_instances
        .iter_mut()
        .find(|instance| instance.anchor == id)
        .with_context(|| format!("unknown prefab instance {id:?}"))
}

fn capture(scene: &EntityScene, targets: &[String]) -> Result<PrefabDefinition> {
    ensure!(!targets.is_empty(), "Select at least one entity to capture");
    let mut included: HashSet<_> = targets.iter().map(String::as_str).collect();
    ensure!(
        included.len() == targets.len()
            && included
                .iter()
                .all(|id| scene.entities.iter().any(|e| e.id == *id)),
        "Prefab capture requires unique entity IDs from this scene"
    );
    for index in scene.ordered()? {
        let entity = &scene.entities[index];
        if entity
            .parent
            .as_deref()
            .is_some_and(|parent| included.contains(parent))
        {
            included.insert(entity.id.as_str());
        }
    }
    ensure!(
        !included.iter().any(|id| scene.prefab_member(id).is_some()
            || scene
                .prefab_instances
                .iter()
                .any(|instance| instance.anchor == *id)),
        "Detach linked prefab entities before capturing them"
    );
    scene.validate_reference_subset(&included)?;
    let entities = scene
        .entities
        .iter()
        .filter(|entity| included.contains(entity.id.as_str()))
        .map(|entity| {
            let mut entity = entity.clone();
            entity.components.clear_resolved_behavior_graph();
            if entity
                .parent
                .as_deref()
                .is_some_and(|parent| !included.contains(parent))
            {
                entity.parent = None;
            }
            entity
        })
        .collect();
    Ok(PrefabDefinition {
        version: PREFAB_VERSION,
        entities,
        instances: Vec::new(),
    })
}

fn define(project: &mut Project, id: String, definition: PrefabDefinition) -> Result<Change> {
    let mut library = project.prefabs.clone();
    library.insert(id, definition);
    replace_library(project, library, None)
}

fn replace_library(
    project: &mut Project,
    library: PrefabLibrary,
    mut edited: Option<(usize, EntityScene)>,
) -> Result<Change> {
    let resolved = ResolvedPrefabLibrary::new(&library)?;
    project.validate_prefab_materials(&library)?;
    for definition in library.values() {
        crate::script_properties::validate_prefab_references(&definition.entities, &library)?;
    }
    let entities = || library.values().flat_map(|definition| &definition.entities);
    let mut pending = PendingEntityAssets::default();
    pending.prepare_meshes(project, entities().flat_map(Entity::mesh_ids))?;
    pending.prepare_skins(project, entities().filter_map(Entity::skin_id))?;
    pending.prepare_decals(project, entities().flat_map(Entity::decal_textures))?;
    pending.prepare_sprites(project, entities().flat_map(Entity::sprite_texture_ids))?;
    project.validate_prefab_skins(&library, &pending)?;
    project.validate_prefab_sprite_animations(&library, &pending)?;
    let mut scenes = Vec::new();
    for (index, scene) in project.scenes.iter().enumerate() {
        let Some(source) = scene
            .entities()
            .filter(|source| !source.prefab_instances.is_empty())
        else {
            continue;
        };
        let mut draft = if edited.as_ref().is_some_and(|(scene, _)| *scene == index) {
            edited.take().expect("matching edit").1
        } else {
            source.clone()
        };
        draft
            .resolve_prefabs_with(&resolved)
            .and_then(|()| draft.resolve_behavior_graphs(project.behavior_graphs()))
            .and_then(|()| draft.validate())
            .and_then(|()| {
                crate::script_properties::validate_prefab_references(&draft.entities, &library)
            })
            .with_context(|| format!("scene {:?}", scene.id))?;
        project.validate_entity_assets_with_pending(index, &draft, &pending, None)?;
        if &draft != source {
            scenes.push((index, draft));
        }
    }
    pending.validate_textures(project, None)?;
    pending.register(project);
    for (index, snapshot) in &mut scenes {
        let Geometry::Entities(target) = &mut project.scenes[*index].geometry else {
            unreachable!("history stores the authored scene index")
        };
        mem::swap(target, snapshot);
    }
    Ok(Change::Prefabs(
        mem::replace(&mut project.prefabs, library),
        scenes,
    ))
}
