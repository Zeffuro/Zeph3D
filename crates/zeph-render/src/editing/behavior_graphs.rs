use std::{collections::BTreeMap, mem};

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use crate::{
    BehaviorGraphBinding, BehaviorStateMachine, EntityScene, Geometry, Project,
    prefab::ResolvedPrefabLibrary,
};

use super::{Change, EditCommand, EntityPropertyEdit, changes, entities};

mod owners;

#[cfg(test)]
mod tests;

pub use owners::BehaviorGraphOwner;
use owners::BindingEdits;

pub(super) fn set(
    project: &mut Project,
    id: AssetId,
    graph: BehaviorStateMachine,
) -> Result<Change> {
    apply_definition(project, id, graph, BindingEdits::default(), false)
}

pub(super) fn migrate(
    project: &mut Project,
    id: AssetId,
    graph: BehaviorStateMachine,
    bindings: Vec<(BehaviorGraphOwner, BehaviorGraphBinding)>,
) -> Result<Change> {
    ensure!(
        project.behavior_graphs().contains_key(&id),
        "unknown gameplay graph {id}"
    );
    let mut expected = project.behavior_graph_bindings(&id);
    let mut edits = BindingEdits::default();
    for (owner, binding) in bindings {
        let current = expected.remove(&owner).with_context(|| {
            format!("unexpected or duplicate gameplay graph binding on {owner}")
        })?;
        ensure!(
            binding.graph == id,
            "gameplay graph binding on {owner} must refer to {id}"
        );
        if matches!(owner, BehaviorGraphOwner::RecipeGenerated { .. }) {
            binding
                .resolve(&graph)
                .with_context(|| format!("gameplay graph binding on {owner}"))?;
        }
        if binding != current {
            edits.set(project, &owner, &binding)?;
        }
    }
    if let Some((owner, _)) = expected.first_key_value() {
        anyhow::bail!("missing migrated gameplay graph binding on {owner}");
    }
    apply_definition(project, id, graph, edits, true)
}

fn apply_definition(
    project: &mut Project,
    id: AssetId,
    graph: BehaviorStateMachine,
    edits: BindingEdits,
    validate_triggers: bool,
) -> Result<Change> {
    let BindingEdits { prefabs, scenes } = edits;
    let rebuild_prefabs = prefabs.is_some();
    let before_prefabs = prefabs.map(|library| mem::replace(&mut project.prefabs, library));
    let before = project.behavior_graphs.insert(id.clone(), graph);
    let mut inverse = Change::BehaviorGraph {
        id: id.clone(),
        graph: before.map(Box::new),
        prefabs: before_prefabs,
        entities: Vec::new(),
    };
    match resolve_affected(project, &id, scenes, rebuild_prefabs, validate_triggers) {
        Ok(mut scenes) => {
            for (scene, resolved) in &mut scenes {
                let Geometry::Entities(target) = &mut project.scenes[*scene].geometry else {
                    unreachable!("resolved scenes are authored entity scenes")
                };
                mem::swap(target, resolved);
            }
            let Change::BehaviorGraph { entities, .. } = &mut inverse else {
                unreachable!()
            };
            *entities = scenes;
            Ok(inverse)
        }
        Err(error) => {
            changes::reverse(project, std::slice::from_mut(&mut inverse));
            Err(error)
        }
    }
}

fn resolve_affected(
    project: &Project,
    id: &AssetId,
    mut drafts: BTreeMap<usize, EntityScene>,
    rebuild_prefabs: bool,
    validate_triggers: bool,
) -> Result<Vec<(usize, EntityScene)>> {
    project.validate_behavior_graphs(project.input_map())?;
    project.validate_prefab_behavior_machines(
        &project.prefabs,
        project.input_map(),
        project.game_variables(),
    )?;
    let resolved_prefabs = (rebuild_prefabs
        || drafts
            .values()
            .any(|scene| !scene.prefab_instances.is_empty()))
    .then(|| ResolvedPrefabLibrary::new(&project.prefabs))
    .transpose()?;
    let mut scenes = Vec::new();
    for (index, scene) in project.scenes.iter().enumerate() {
        let Some(source) = scene.entities() else {
            continue;
        };
        let uses_graph = |entity: &crate::Entity| {
            entity
                .components
                .behavior_graph_binding()
                .is_some_and(|binding| &binding.graph == id)
        };
        let rebuild_instances = rebuild_prefabs
            && source
                .prefab_members
                .values()
                .any(|member| uses_graph(&member.base));
        let draft = drafts.remove(&index);
        if draft.is_none() && !rebuild_instances && !source.entities.iter().any(uses_graph) {
            continue;
        }
        let relink = rebuild_instances || draft.is_some();
        let mut candidate = draft.unwrap_or_else(|| source.clone());
        (|| -> Result<()> {
            if relink && let Some(library) = &resolved_prefabs {
                candidate.resolve_prefabs_with(library)?;
            }
            candidate.resolve_behavior_graphs(project.behavior_graphs())?;
            candidate.validate()?;
            if validate_triggers {
                for entity in candidate
                    .entities
                    .iter()
                    .filter(|entity| uses_graph(entity))
                {
                    if let Some(machine) = entity.components.effective_behavior_state_machine() {
                        candidate.validate_behavior_machine_triggers(&entity.id, machine)?;
                    }
                }
            }
            project.validate_entity_assets(index, &candidate)
        })()
        .with_context(|| format!("gameplay graph {id} used by scene {:?}", scene.id))?;
        scenes.push((index, candidate));
    }
    Ok(scenes)
}

pub(super) fn share(
    project: &mut Project,
    scene: &str,
    entity: &str,
    id: AssetId,
) -> Result<Change> {
    ensure!(
        !project.behavior_graphs().contains_key(&id),
        "gameplay graph {id} already exists"
    );
    let (_, source) = super::prefabs::authored(project, scene)?;
    let graph = source
        .entities
        .iter()
        .find(|row| row.id == entity)
        .and_then(|row| row.components.behavior_state_machine())
        .context("select an entity with an inline gameplay state machine")?
        .clone();
    let binding = BehaviorGraphBinding::identity(id.clone(), &graph)?;
    let mut inverse = set(project, id, graph)?;
    let outcome = entities::apply(
        project,
        EditCommand::SetEntityProperty {
            scene: scene.to_owned(),
            entities: vec![entity.to_owned()],
            property: EntityPropertyEdit::BehaviorGraphBinding {
                value: Some(Box::new(binding)),
            },
        },
    );
    match outcome {
        Ok(Change::Entities(index, before)) => {
            let Change::BehaviorGraph { entities, .. } = &mut inverse else {
                unreachable!()
            };
            entities.push((index, *before));
            Ok(inverse)
        }
        Ok(_) => unreachable!("a component edit replaces the entity scene"),
        Err(error) => {
            changes::reverse(project, std::slice::from_mut(&mut inverse));
            Err(error)
        }
    }
}
