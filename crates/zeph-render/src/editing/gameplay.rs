use std::{collections::BTreeMap, mem};

use anyhow::{Context, Result, bail, ensure};
use zeph_ui::WidgetId;

use zeph_asset::AssetId;
use zeph_streamline::Uuid;

use crate::{
    GameplaySaveSettings, GameplayUiAction, GameplayValue, GameplayVisibilityBinding,
    HudGameplayLabelBinding, Project, SaveSlotAction,
};

use super::changes::{Change, entity_scene_mut};

pub(super) fn set_value(
    project: &mut Project,
    scene: &str,
    name: String,
    value: Option<GameplayValue>,
) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let definition = &project.scenes[index];
    let entities = definition
        .entities()
        .context("Gameplay variables require an authored entity scene")?;
    let mut values = entities.gameplay_values.clone();
    if let Some(value) = value {
        set_typed_value(&mut values, name, value)?;
    } else {
        if let Some((entity, _)) = entities
            .behavior_machines()
            .find(|(_, machine)| machine.reads_or_writes(&name))
        {
            bail!(
                "Disconnect gameplay variable {name:?} from the gameplay state machine on {entity:?} before removing it"
            );
        }
        for entity in &entities.entities {
            if project.animation_machine(entity)?.is_some_and(|machine| {
                machine
                    .value_references()
                    .any(|(variable, _)| variable == name)
            }) {
                bail!(
                    "Disconnect gameplay variable {name:?} from the animation state machine on {:?} before removing it",
                    entity.id
                );
            }
        }
        if let Some(collider) = entities.character.as_ref().and_then(|character| {
            character.colliders.iter().find(|collider| {
                collider
                    .connections
                    .iter()
                    .any(|connection| connection.variable == name)
            })
        }) {
            bail!(
                "Disconnect gameplay variable {name:?} from trigger {:?} before removing it",
                collider.entity
            );
        }
        if let Some((sensor, _)) = entities.sensor_connections.iter().find(|(_, connections)| {
            connections
                .iter()
                .any(|connection| connection.variable == name)
        }) {
            bail!(
                "Disconnect gameplay variable {name:?} from 2D sensor {sensor:?} before removing it"
            );
        }
        if let Some((id, _)) = entities.box_triggers_3d().find(|(_, trigger)| {
            trigger
                .connections
                .iter()
                .any(|connection| connection.variable == name)
        }) {
            bail!(
                "Disconnect gameplay variable {name:?} from Box Trigger 3D {id:?} before removing it"
            );
        }
        if let Some((id, _)) = entities.bone_triggers_3d().find(|(_, trigger)| {
            trigger
                .connections
                .iter()
                .any(|connection| connection.variable == name)
        }) {
            bail!(
                "Disconnect gameplay variable {name:?} from Bone Trigger 3D {id:?} before removing it"
            );
        }
        if let Some(label) = definition.runtime_ui.as_ref().and_then(|ui| {
            ui.gameplay_labels
                .iter()
                .find(|label| label.variable == name)
        }) {
            bail!(
                "Unbind gameplay variable {name:?} from HUD label {} before removing it",
                label.widget
            );
        }
        if let Some(binding) = definition.runtime_ui.as_ref().and_then(|ui| {
            ui.gameplay_visibility
                .iter()
                .find(|binding| binding.variable == name)
        }) {
            bail!(
                "Unbind gameplay variable {name:?} from widget {} visibility before removing it",
                binding.widget
            );
        }
        if let Some((id, _)) = definition
            .runtime_ui_bindings()
            .flat_map(|ui| ui.gameplay_actions.iter())
            .find(|(_, action)| action.variable == name)
        {
            bail!("Unbind gameplay variable {name:?} from UI action {id} before removing it");
        }
        if let Some((id, _)) = definition
            .runtime_ui_bindings()
            .filter_map(|ui| project.runtime_ui(ui.document()))
            .flat_map(|document| document.progress_bars())
            .find(|(_, bar)| bar.variable.as_deref() == Some(&name))
        {
            bail!("Unbind gameplay variable {name:?} from progress bar {id} before removing it");
        }
        if let Some(binding) = definition
            .runtime_ui_bindings()
            .filter_map(|ui| project.runtime_ui(ui.document()))
            .flat_map(crate::runtime_ui::item_lists::bindings)
            .find(|binding| binding.variables().any(|variable| variable == name))
        {
            bail!(
                "Unbind gameplay variable {name:?} from item list {} before removing it",
                binding.widget
            );
        }
        values.remove(&name);
    }
    zeph_scene::validate_gameplay_values(&values)?;
    let target = &mut entity_scene_mut(project, index).gameplay_values;
    Ok(Change::GameplayValues(index, mem::replace(target, values)))
}

fn set_typed_value(
    values: &mut BTreeMap<String, GameplayValue>,
    name: String,
    value: GameplayValue,
) -> Result<()> {
    ensure!(
        values
            .get(&name)
            .is_none_or(|old| old.type_label() == value.type_label()),
        "Gameplay variable {name:?} already has a different type"
    );
    values.insert(name, value);
    Ok(())
}

pub(super) fn set_game_variable(
    project: &mut Project,
    name: String,
    value: Option<GameplayValue>,
) -> Result<Change> {
    let mut defaults = project.game_variables.clone();
    if let Some(value) = value {
        set_typed_value(&mut defaults, name, value)?;
    } else {
        defaults.remove(&name);
    }
    zeph_scene::validate_gameplay_values(&defaults).context("game variables")?;
    if defaults != project.game_variables {
        if let Some(settings) = project.gameplay_saves() {
            settings.validate(&defaults)?;
        }
        project.validate_default_runtime_ui_gameplay(&defaults)?;
        project.validate_prefab_animation_machines(
            &project.prefabs,
            project.input_map(),
            &defaults,
        )?;
        project.validate_prefab_behavior_machines(
            &project.prefabs,
            project.input_map(),
            &defaults,
        )?;
        for scene in &project.scenes {
            crate::gameplay_variables::validate_scene(scene, &defaults)
                .with_context(|| format!("game variables used by scene {:?}", scene.id))?;
            if let Some(entities) = scene.entities() {
                let values = crate::gameplay_variables::declarations(Some(entities), &defaults);
                project
                    .validate_scene_animation_machines(entities, project.input_map(), &values)
                    .with_context(|| format!("game variables used by scene {:?}", scene.id))?;
            }
            for document in scene
                .runtime_ui_bindings()
                .filter_map(|ui| project.runtime_ui(ui.document()))
            {
                let values = crate::gameplay_variables::declarations(scene.entities(), &defaults);
                crate::runtime_ui::progress::validate(document, &values)
                    .with_context(|| format!("game variables used by scene {:?}", scene.id))?;
                crate::runtime_ui::item_lists::validate(document, &values)
                    .with_context(|| format!("game variables used by scene {:?}", scene.id))?;
            }
        }
    }
    Ok(Change::GameVariables(mem::replace(
        &mut project.game_variables,
        defaults,
    )))
}

pub(super) fn set_save_settings(
    project: &mut Project,
    settings: Option<GameplaySaveSettings>,
    project_id: Uuid,
) -> Result<Change> {
    ensure!(!project_id.is_nil(), "project_id must be a nonzero UUID");
    ensure!(
        project.project_id().is_none_or(|id| id == project_id),
        "The title already has a stable project ID"
    );
    if let Some(settings) = &settings {
        settings.validate(project.game_variables())?;
    }
    if settings != project.gameplay_saves {
        for root in project.authored_runtime_ui_roots() {
            if let Some(document) = project.runtime_ui(root.document()) {
                document.visit_host_actions(|widget, layer, id| {
                    if id.as_str().starts_with(SaveSlotAction::PREFIX) {
                        crate::gameplay_saves::validate_action(
                            settings.as_ref(),
                            widget,
                            layer,
                            id,
                        )?;
                    }
                    Ok(())
                })?;
            }
        }
    }
    let previous_id = project.project_id;
    if settings.is_some() {
        project.project_id = Some(project_id);
    }
    Ok(Change::ProjectIdentity(
        previous_id,
        project.nvidia,
        mem::replace(&mut project.gameplay_saves, settings),
    ))
}

pub(super) fn set_ui_action(
    project: &mut Project,
    scene: &str,
    id: AssetId,
    binding: Option<GameplayUiAction>,
) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let definition = &project.scenes[index];
    let mut ui = definition.require_local_runtime_ui()?.clone();
    ensure!(
        crate::runtime_ui::is_gameplay_action(&id),
        "Gameplay action IDs start with gameplay/"
    );
    let document = project
        .runtime_ui(ui.document())
        .context("Runtime UI document is missing")?;
    if let Some(binding) = binding {
        ui.gameplay_actions.insert(id.to_string(), binding);
    } else {
        document.visit_host_actions(|widget, _, action| {
            ensure!(
                *action != id,
                "Remove gameplay action {id} from widget {widget} before deleting it"
            );
            Ok(())
        })?;
        ui.gameplay_actions.remove(id.as_str());
    }
    let entities = definition
        .entities()
        .context("Gameplay button actions require an authored entity scene")?;
    ui.validate_gameplay_actions(&project.gameplay_variables_for(Some(entities)))?;
    let target = &mut project.scenes[index]
        .runtime_ui
        .as_mut()
        .unwrap()
        .gameplay_actions;
    Ok(Change::GameplayUiActions(
        index,
        mem::replace(target, ui.gameplay_actions),
    ))
}

pub(super) fn set_hud_gameplay_label(
    project: &mut Project,
    scene: &str,
    widget: WidgetId,
    binding: Option<HudGameplayLabelBinding>,
) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let definition = &project.scenes[index];
    let mut ui = definition.require_local_runtime_ui()?.clone();
    let document = project
        .runtime_ui(ui.document())
        .context("Runtime UI document is missing")?;
    ui.set_gameplay_label(widget, binding);
    let entities = definition
        .entities()
        .context("Gameplay label bindings require an authored entity scene")?;
    ui.validate_gameplay_variables(&project.gameplay_variables_for(Some(entities)))?;
    project.validate_scene_ui_binding(definition, &ui, document)?;
    let target = &mut project.scenes[index]
        .runtime_ui
        .as_mut()
        .unwrap()
        .gameplay_labels;
    Ok(Change::HudGameplayLabels(
        index,
        mem::replace(target, ui.gameplay_labels),
    ))
}

pub(super) fn set_widget_visibility(
    project: &mut Project,
    scene: &str,
    widget: WidgetId,
    binding: Option<GameplayVisibilityBinding>,
) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let definition = &project.scenes[index];
    let mut ui = definition.require_local_runtime_ui()?.clone();
    let document = project
        .runtime_ui(ui.document())
        .context("Runtime UI document is missing")?;
    ensure!(
        document.nodes.iter().any(|node| node.id == widget),
        "Widget {widget} is missing from this scene's UI"
    );
    let entities = definition
        .entities()
        .context("Gameplay visibility requires an authored entity scene")?;
    ui.set_gameplay_visibility(widget, binding);
    ui.validate_gameplay_visibility(&project.gameplay_variables_for(Some(entities)))?;
    project.validate_scene_ui_binding(definition, &ui, document)?;
    let target = &mut project.scenes[index]
        .runtime_ui
        .as_mut()
        .expect("scene has Runtime UI")
        .gameplay_visibility;
    Ok(Change::GameplayVisibility(
        index,
        mem::replace(target, ui.gameplay_visibility),
    ))
}

#[cfg(test)]
mod tests;
