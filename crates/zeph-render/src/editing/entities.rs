use std::mem;

use anyhow::{Context, Result, ensure};

use crate::{Entity, EntityScene, Geometry, Project};

use super::{Change, EditCommand};

pub(super) fn apply(project: &mut Project, command: EditCommand) -> Result<Change> {
    let scene = match &command {
        EditCommand::CreateEntity { scene, .. }
        | EditCommand::DeleteEntity { scene, .. }
        | EditCommand::RenameEntity { scene, .. }
        | EditCommand::SetEntityTransform { scene, .. }
        | EditCommand::ReparentEntity { scene, .. }
        | EditCommand::SetEntityVisual { scene, .. } => scene,
        _ => unreachable!("expected an entity edit"),
    };
    let index = project.scene_index(Some(scene))?;
    let mut draft = project.scenes[index]
        .entities()
        .with_context(|| format!("scene {scene:?} has no authored entities"))?
        .clone();
    match command {
        EditCommand::CreateEntity { entity, .. } => draft.entities.push(entity),
        EditCommand::DeleteEntity { entity, .. } => {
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
        }
        EditCommand::RenameEntity { entity, name, .. } => {
            entity_mut(&mut draft, &entity)?.name = name;
        }
        EditCommand::SetEntityTransform {
            entity, transform, ..
        } => {
            entity_mut(&mut draft, &entity)?.transform = transform;
        }
        EditCommand::ReparentEntity { entity, parent, .. } => {
            entity_mut(&mut draft, &entity)?.parent = parent;
        }
        EditCommand::SetEntityVisual { entity, visual, .. } => {
            entity_mut(&mut draft, &entity)?.visual = visual;
        }
        _ => unreachable!("expected an entity edit"),
    }
    replace(project, index, draft)
}

fn entity_mut<'a>(draft: &'a mut EntityScene, id: &str) -> Result<&'a mut Entity> {
    draft
        .entities
        .iter_mut()
        .find(|row| row.id == id)
        .with_context(|| format!("unknown entity {id:?}"))
}

pub(super) fn replace(
    project: &mut Project,
    scene: usize,
    snapshot: EntityScene,
) -> Result<Change> {
    snapshot.validate()?;
    project.validate_entity_assets(&snapshot)?;
    let Geometry::Entities(target) = &mut project.scenes[scene].geometry else {
        unreachable!("history stores the authored scene index")
    };
    Ok(Change::Entities {
        scene,
        snapshot: mem::replace(target, snapshot),
    })
}
