use std::{
    collections::{HashMap, HashSet},
    mem,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, SkinAsset};

use crate::{
    Entity, EntityClipboard, EntityScene, EntityTransform, Geometry, Project,
    prefab::{Placement, ResolvedPrefabLibrary},
    project_meshes::PendingEntityAssets,
};

use super::{Change, EditCommand, EditSession, EntityPropertyEdit, ReparentMode};

#[cfg(test)]
mod transform_tests;

impl EditSession {
    pub fn copy_entities(&self, scene: &str, ids: &[String]) -> Result<EntityClipboard> {
        ensure!(
            self.transaction.is_none(),
            "Finish or cancel the current edit first"
        );
        let (_, source) = super::prefabs::authored(&self.project, scene)?;
        EntityClipboard::capture(&self.project, source, ids)
    }
}

pub(super) fn apply(project: &mut Project, command: EditCommand) -> Result<Change> {
    let scene = match &command {
        EditCommand::CreateEntity { scene, .. }
        | EditCommand::DuplicateEntities { scene, .. }
        | EditCommand::PasteEntities { scene, .. }
        | EditCommand::DeleteEntity { scene, .. }
        | EditCommand::RenameEntity { scene, .. }
        | EditCommand::ReparentEntity { scene, .. }
        | EditCommand::SetEntityEditorState { scene, .. }
        | EditCommand::SetEntityVisual { scene, .. }
        | EditCommand::SetParticleEmitter { scene, .. }
        | EditCommand::SetTerrain { scene, .. }
        | EditCommand::SculptTerrain { scene, .. }
        | EditCommand::SetEntityProperty { scene, .. } => scene,
        _ => unreachable!("expected an entity edit"),
    };
    let index = project.scene_index(Some(scene))?;
    let source = project.scenes[index]
        .entities()
        .with_context(|| format!("scene {scene:?} has no authored entities"))?;
    let mut draft = source.clone();
    match command {
        EditCommand::CreateEntity { entity, .. } => draft.entities.push(entity),
        EditCommand::DuplicateEntities { entities, .. } => {
            let selected = source.select_subtrees(&entities)?;
            let library = source
                .prefab_instances
                .iter()
                .any(|instance| selected.ids.contains(instance.anchor.as_str()))
                .then(|| ResolvedPrefabLibrary::new(&project.prefabs))
                .transpose()?;
            draft.insert_subtrees(
                source,
                &selected.indices,
                Placement::Sibling,
                library.as_ref(),
            )?;
            return replace(project, index, draft);
        }
        EditCommand::PasteEntities {
            clipboard, parent, ..
        } => {
            clipboard.insert(project, &mut draft, parent.as_deref())?;
            return replace(project, index, draft);
        }
        EditCommand::DeleteEntity { entity, .. } => {
            ensure!(
                !source.has_character_collider(&entity),
                "Remove the collider for {entity:?} in Scene Settings → Character before deleting the entity"
            );
            ensure!(
                !draft
                    .entities
                    .iter()
                    .any(|child| child.parent.as_deref() == Some(&entity)),
                "entity {entity:?} still has children"
            );
            let position = draft
                .entities
                .iter()
                .position(|row| row.id == entity)
                .with_context(|| format!("unknown entity {entity:?}"))?;
            draft.entities.remove(position);
            draft.particle_emitters.remove(&entity);
            draft.editor_states.remove(&entity);
        }
        EditCommand::RenameEntity { entity, name, .. } => {
            entity_mut(&mut draft, &entity)?.name = name;
        }
        EditCommand::SetEntityEditorState { entity, state, .. } => {
            entity_index(&draft, &entity)?;
            draft.set_editor_state(entity, state);
        }
        EditCommand::ReparentEntity {
            entity,
            parent,
            mode,
            ..
        } => {
            let index = entity_index(&draft, &entity)?;
            match mode {
                ReparentMode::KeepLocal => draft.entities[index].parent = parent,
                ReparentMode::KeepWorld => {
                    if draft.entities[index].parent != parent {
                        ensure!(
                            draft.prefab_member(&entity).is_none(),
                            "Detach the prefab before reparenting a linked entity"
                        );
                        draft.reparent_keep_world(index, parent).with_context(|| {
                            format!("Cannot keep the world transform when reparenting {entity:?}")
                        })?;
                    }
                }
            }
        }
        EditCommand::SetEntityVisual { entity, visual, .. } => {
            entity_mut(&mut draft, &entity)?.visual = visual;
        }
        EditCommand::SetParticleEmitter {
            entity, emitter, ..
        } => {
            entity_index(&draft, &entity)?;
            if let Some(emitter) = emitter {
                draft.particle_emitters.insert(entity, emitter);
            } else {
                draft.particle_emitters.remove(&entity);
            }
            return replace(project, index, draft);
        }
        EditCommand::SetTerrain { terrain, .. } => {
            draft.terrain = terrain;
            return replace(project, index, draft);
        }
        EditCommand::SculptTerrain { brush, .. } => {
            draft
                .terrain
                .as_mut()
                .context("scene has no authored terrain")?
                .sculpt(brush)?;
            return replace(project, index, draft);
        }
        EditCommand::SetEntityProperty {
            entities, property, ..
        } => set_property(&mut draft, &entities, &property)?,
        _ => unreachable!("expected an entity edit"),
    }
    draft.update_prefab_overrides(project.scenes[index].entities().expect("authored scene"))?;
    replace(project, index, draft)
}

fn set_property(
    draft: &mut EntityScene,
    ids: &[String],
    property: &EntityPropertyEdit,
) -> Result<()> {
    ensure!(
        !ids.is_empty(),
        "select at least one entity to edit a property"
    );
    ensure!(
        ids.len() <= draft.entities.len(),
        "property edit has more targets than the scene has entities"
    );
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        ensure!(seen.insert(id), "duplicate entity {id:?} in property edit");
        let entity = entity_mut(draft, id)?;
        match property {
            EntityPropertyEdit::Name { value } => entity.name.clone_from(value),
            EntityPropertyEdit::Transform {
                property,
                axis,
                value,
            } => {
                property.values_mut(&mut entity.transform)[axis.index()] = *value;
            }
            EntityPropertyEdit::Visual { value } => entity.visual.clone_from(value),
            EntityPropertyEdit::ComponentPresence { component, present } => {
                entity.components.set_present(component, *present)?;
            }
            EntityPropertyEdit::Component {
                component,
                property,
                value,
            } => {
                entity
                    .components
                    .set_field(component, property, value.clone())?;
            }
            EntityPropertyEdit::ComponentFields { component, fields } => {
                entity.components.set_fields(component, fields)?;
            }
        }
    }
    Ok(())
}

fn entity_index(draft: &EntityScene, id: &str) -> Result<usize> {
    draft
        .entities
        .iter()
        .position(|row| row.id == id)
        .with_context(|| format!("unknown entity {id:?}"))
}

fn entity_mut<'a>(draft: &'a mut EntityScene, id: &str) -> Result<&'a mut Entity> {
    let index = entity_index(draft, id)?;
    Ok(&mut draft.entities[index])
}

pub(super) fn set_transform(
    project: &mut Project,
    scene: &str,
    entity: &str,
    transform: EntityTransform,
) -> Result<Change> {
    let scene_index = project.scene_index(Some(scene))?;
    let Geometry::Entities(target) = &mut project.scenes[scene_index].geometry else {
        anyhow::bail!("scene {scene:?} has no authored entities");
    };
    let entity = entity_index(target, entity)?;
    if target.prefab_member(&target.entities[entity].id).is_some() {
        let mut draft = target.clone();
        draft.entities[entity].transform = transform;
        draft.update_prefab_overrides(target)?;
        return replace(project, scene_index, draft);
    }
    let previous = mem::replace(&mut target.entities[entity].transform, transform);
    if let Err(error) = target.validate_transformed_entity(entity) {
        target.entities[entity].transform = previous;
        return Err(error);
    }
    Ok(Change::Transform(scene_index, entity, previous))
}

pub(super) fn set_translations(
    project: &mut Project,
    scene: &str,
    translations: &[(&str, [f32; 3])],
) -> Result<Change> {
    let (index, source) = super::prefabs::authored(project, scene)?;
    ensure!(
        !translations.is_empty() && translations.len() <= source.entities.len(),
        "choose one or more distinct entities in the scene"
    );
    let mut draft = source.clone();
    let mut remaining = HashMap::with_capacity(translations.len());
    for (id, translation) in translations {
        ensure!(
            remaining.insert(*id, *translation).is_none(),
            "duplicate position for entity {id:?}"
        );
    }
    for entity in &mut draft.entities {
        if let Some(translation) = remaining.remove(entity.id.as_str()) {
            entity.transform.translation = translation;
        }
    }
    if let Some(id) = remaining.keys().next() {
        anyhow::bail!("unknown entity {id:?}");
    }
    draft.update_prefab_overrides(source)?;
    replace(project, index, draft)
}

pub(super) fn replace(
    project: &mut Project,
    scene: usize,
    snapshot: EntityScene,
) -> Result<Change> {
    replace_with_avatar(project, scene, snapshot, None)
}

pub(super) fn replace_with_avatar(
    project: &mut Project,
    scene: usize,
    snapshot: EntityScene,
    avatar: Option<(&AssetId, &SkinAsset)>,
) -> Result<Change> {
    snapshot.validate()?;
    let mut pending = PendingEntityAssets::default();
    pending.prepare_meshes(project, snapshot.mesh_ids())?;
    pending.prepare_skins(project, snapshot.skin_ids())?;
    pending.prepare_decals(
        project,
        snapshot.entities.iter().filter_map(Entity::decal_texture),
    )?;
    pending.validate_textures(project, avatar)?;
    project.validate_entity_assets_with_pending(
        scene,
        &snapshot,
        &pending,
        avatar.map(|(_, asset)| asset),
    )?;
    pending.register(project);
    Ok(swap_scene(project, scene, snapshot))
}

fn swap_scene(project: &mut Project, scene: usize, snapshot: EntityScene) -> Change {
    let Geometry::Entities(target) = &mut project.scenes[scene].geometry else {
        unreachable!("history stores the authored scene index")
    };
    Change::Entities(scene, Box::new(mem::replace(target, snapshot)))
}
