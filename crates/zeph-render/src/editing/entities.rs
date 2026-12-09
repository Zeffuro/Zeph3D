use std::{
    collections::{HashMap, HashSet},
    mem,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, SkinAsset};

use crate::{
    Entity, EntityClipboard, EntityScene, EntityTransform, FootPlacementBinding, Geometry, Project,
    Scene,
    components::ANIMATION_STATE_MACHINE_ID,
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
        | EditCommand::PlaceMeshOnGround { scene, .. }
        | EditCommand::DuplicateEntities { scene, .. }
        | EditCommand::PasteEntities { scene, .. }
        | EditCommand::DeleteEntity { scene, .. }
        | EditCommand::RenameEntity { scene, .. }
        | EditCommand::ReparentEntity { scene, .. }
        | EditCommand::SetEntityEditorState { scene, .. }
        | EditCommand::SetEntityVisual { scene, .. }
        | EditCommand::SetParticleEmitter { scene, .. }
        | EditCommand::SetSensorConnections2d { scene, .. }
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
        EditCommand::PlaceMeshOnGround { mut entity, .. } => {
            let Some(crate::EntityVisual::Mesh { asset, .. }) = &entity.visual else {
                anyhow::bail!("Ground placement requires a static mesh");
            };
            ensure!(
                entity.parent.is_none()
                    && entity.transform.scale == [1.0; 3]
                    && entity.transform.rotation_degrees == [0.0; 3],
                "Ground placement requires an unrotated root with unit scale"
            );
            let mut pending = PendingEntityAssets::default();
            pending.prepare_meshes(project, [asset])?;
            let mesh = pending
                .mesh(project, asset)
                .context("Missing cooked placement mesh")?;
            let shape = crate::asset_placement::mesh_shape(
                mesh,
                project.scenes[index].source_mesh_coordinates,
            );
            entity.transform.translation[1] -= shape.base_y();
            draft.entities.push(entity);
            return replace_with_pending(project, index, draft, None, pending);
        }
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
            if draft
                .character
                .as_ref()
                .is_some_and(|character| character.actor == entity)
            {
                ensure!(
                    can_remove_character(&project.scenes[index], source),
                    "Assign a different Character Controller root or detach the scene's runtime UI before deleting {entity:?}"
                );
                draft.character = None;
            } else if let Some(character) = &mut draft.character {
                if character.camera_pivot.as_deref() == Some(entity.as_str()) {
                    character.camera = character.camera_config(source)?;
                    character.camera_pivot = None;
                }
                if character
                    .resolved_foot_placement()
                    .is_some_and(|(visual, _)| visual == entity)
                {
                    character.set_foot_placement(None);
                }
                if character.first_person_body.as_deref() == Some(entity.as_str()) {
                    character.first_person_body = None;
                }
            }
            draft.entities.remove(position);
            draft.particle_emitters.remove(&entity);
            draft.sensor_connections.remove(&entity);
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
                        ensure!(
                            draft.entities[index]
                                .components
                                .bone_trigger_3d()
                                .is_none_or(|trigger| trigger.joint.is_none()),
                            "Use Keep Local to reparent a configured Bone Trigger 3D, or clear its Joint first"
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
        EditCommand::SetSensorConnections2d {
            entity,
            connections,
            ..
        } => {
            let row = entity_mut(&mut draft, &entity)?;
            ensure!(
                row.components.collider_2d().is_some(),
                "Add a 2D collider to {entity:?} before assigning connections"
            );
            if connections.is_empty() {
                draft.sensor_connections.remove(&entity);
            } else {
                draft.sensor_connections.insert(entity, connections);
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
            entities,
            property: EntityPropertyEdit::RevertPrefab { properties },
            ..
        } => {
            draft.revert_prefab_properties(&project.prefabs, &entities, &properties)?;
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

pub(super) fn can_remove_character(scene: &Scene, entities: &EntityScene) -> bool {
    entities.navigation.is_some() || entities.duel.is_some() || scene.runtime_ui_id().is_none()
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
    if matches!(
        property,
        EntityPropertyEdit::ReplaceLocomotionWithAnimationStateMachine { .. }
    ) {
        let character = draft
            .character
            .as_mut()
            .context("scene has no Character Controller")?;
        ensure!(
            character
                .locomotion
                .as_ref()
                .is_some_and(|locomotion| ids.len() == 1 && ids[0] == locomotion.visual),
            "select the single visual driven by Character Controller Locomotion"
        );
        let facing = character.resolved_facing();
        if let Some((visual, joints)) = character.resolved_foot_placement() {
            character.set_foot_placement(Some(Box::new(FootPlacementBinding {
                visual: visual.into(),
                joints: joints.clone(),
            })));
        }
        character.locomotion = None;
        if character.resolved_facing() != facing {
            character.facing = Some(facing);
        }
    }
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        ensure!(seen.insert(id), "duplicate entity {id:?} in property edit");
        let entity = entity_mut(draft, id)?;
        match property {
            EntityPropertyEdit::RevertPrefab { .. } => {
                unreachable!("revert edits change prefab bindings")
            }
            EntityPropertyEdit::Name { value } => entity.name.clone_from(value),
            EntityPropertyEdit::Transform {
                property,
                axis,
                value,
            } => {
                property.values_mut(&mut entity.transform)[axis.index()] = *value;
            }
            EntityPropertyEdit::TransformFields { fields } => {
                ensure!(!fields.is_empty(), "choose one or more transform fields");
                for (&field, &value) in fields {
                    *field.values_mut(&mut entity.transform) =
                        value.unwrap_or_else(|| *field.values(&EntityTransform::default()));
                }
            }
            EntityPropertyEdit::Visual { value } => entity.visual.clone_from(value),
            EntityPropertyEdit::VisualFields { fields } => fields
                .apply(&mut entity.visual)
                .with_context(|| format!("entity {id:?}"))?,
            EntityPropertyEdit::AnimationStateMachine { value } => {
                entity
                    .components
                    .set_animation_state_machine(value.as_deref())?;
            }
            EntityPropertyEdit::ReplaceLocomotionWithAnimationStateMachine { value } => {
                ensure!(
                    entity.components.get(ANIMATION_STATE_MACHINE_ID).is_none(),
                    "this visual already has an Animation State Machine component"
                );
                entity.components.set_animation_state_machine(Some(value))?;
            }
            EntityPropertyEdit::AnimationGraphBinding { value } => {
                entity
                    .components
                    .set_animation_graph_binding(value.as_deref())?;
            }
            EntityPropertyEdit::BehaviorStateMachine { value } => {
                entity
                    .components
                    .set_behavior_state_machine(value.as_deref())?;
            }
            EntityPropertyEdit::BehaviorGraphBinding { value } => {
                entity
                    .components
                    .set_behavior_graph_binding(value.as_deref())?;
            }
            EntityPropertyEdit::SpriteAnimation { value } => {
                entity.components.set_sprite_animation(value.as_deref())?;
            }
            EntityPropertyEdit::ProjectShader { value } => {
                entity.components.set_project_shader(value.as_deref())?;
            }
            EntityPropertyEdit::BoxTrigger3d { value } => {
                entity.components.set_box_trigger_3d(value)?;
            }
            EntityPropertyEdit::BoneTrigger3d { value } => {
                entity.components.set_bone_trigger_3d(value)?;
            }
            EntityPropertyEdit::ComponentPresence { component, present } => {
                entity.components.set_present(component, *present)?;
                if entity.components.collider_2d().is_none() {
                    draft.sensor_connections.remove(id);
                }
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
    replace_with_pending(
        project,
        scene,
        snapshot,
        avatar,
        PendingEntityAssets::default(),
    )
}

fn replace_with_pending(
    project: &mut Project,
    scene: usize,
    mut snapshot: EntityScene,
    avatar: Option<(&AssetId, &SkinAsset)>,
    mut pending: PendingEntityAssets,
) -> Result<Change> {
    snapshot.resolve_behavior_graphs(project.behavior_graphs())?;
    snapshot.validate()?;
    crate::script_properties::validate_prefab_references(&snapshot.entities, &project.prefabs)?;
    pending.prepare_meshes(project, snapshot.mesh_ids())?;
    pending.prepare_skins(project, snapshot.skin_ids())?;
    pending.prepare_decals(
        project,
        snapshot.entities.iter().flat_map(Entity::decal_textures),
    )?;
    pending.prepare_sprites(project, snapshot.sprite_texture_ids())?;
    pending.prepare_terrain_textures(
        project,
        snapshot
            .terrain
            .iter()
            .flat_map(crate::TerrainSettings::texture_ids),
        project.scenes[scene]
            .entities()
            .and_then(|entities| entities.terrain.as_ref()),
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
