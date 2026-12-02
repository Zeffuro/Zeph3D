use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use crate::{
    AnimationGraphBinding, AnimationStateMachine, EntityScene, Project,
    project_meshes::PendingEntityAssets,
};

use super::{Change, EditCommand, EntityPropertyEdit, changes, entities};

#[cfg(test)]
mod tests;

pub(super) fn uses(scene: &EntityScene, id: &AssetId) -> bool {
    scene.entities.iter().any(|entity| {
        entity
            .components
            .animation_graph_binding()
            .is_some_and(|binding| &binding.graph == id)
    })
}

pub(super) fn set(
    project: &mut Project,
    id: AssetId,
    graph: AnimationStateMachine,
) -> Result<Change> {
    let before = project.animation_graphs.insert(id.clone(), graph);
    let mut inverse = Change::AnimationGraph {
        id: id.clone(),
        graph: before.map(Box::new),
        entities: None,
    };
    if let Err(error) = validate_update(project, &id) {
        changes::reverse(project, std::slice::from_mut(&mut inverse));
        return Err(error);
    }
    Ok(inverse)
}

fn validate_update(project: &Project, id: &AssetId) -> Result<()> {
    project.validate_animation_graphs()?;
    project.validate_prefab_skins(&project.prefabs, &PendingEntityAssets::default())?;
    for (index, scene) in project.scenes.iter().enumerate() {
        if let Some(entities) = scene.entities().filter(|entities| uses(entities, id)) {
            project
                .validate_entity_assets_with_pending(
                    index,
                    entities,
                    &PendingEntityAssets::default(),
                    None,
                )
                .with_context(|| format!("animation graph {id} used by scene {:?}", scene.id))?;
        }
    }
    Ok(())
}

pub(super) fn share(
    project: &mut Project,
    scene: &str,
    entity: &str,
    id: AssetId,
) -> Result<Change> {
    ensure!(
        !project.animation_graphs().contains_key(&id),
        "animation graph {id} already exists"
    );
    let (_, source) = super::prefabs::authored(project, scene)?;
    let graph = source
        .entities
        .iter()
        .find(|row| row.id == entity)
        .and_then(|row| row.components.animation_state_machine())
        .context("select an entity with an inline animation state machine")?
        .clone();
    let binding = AnimationGraphBinding {
        graph: id.clone(),
        clips: graph
            .states
            .iter()
            .map(|state| (state.clip.clone(), state.clip.clone()))
            .collect(),
        variables: BTreeMap::new(),
    };
    let mut inverse = set(project, id, graph)?;
    let outcome = entities::apply(
        project,
        EditCommand::SetEntityProperty {
            scene: scene.to_owned(),
            entities: vec![entity.to_owned()],
            property: EntityPropertyEdit::AnimationGraphBinding {
                value: Some(Box::new(binding)),
            },
        },
    );
    match outcome {
        Ok(Change::Entities(index, before)) => {
            let Change::AnimationGraph { entities, .. } = &mut inverse else {
                unreachable!()
            };
            *entities = Some((index, before));
            Ok(inverse)
        }
        Ok(_) => unreachable!("a component edit replaces the entity scene"),
        Err(error) => {
            changes::reverse(project, std::slice::from_mut(&mut inverse));
            Err(error)
        }
    }
}
