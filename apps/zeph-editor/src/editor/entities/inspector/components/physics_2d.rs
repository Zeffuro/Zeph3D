use eframe::egui;
use zeph_render::{
    CharacterTriggerPhase, Entity, Project,
    components::{
        BOX_COLLIDER_2D_ID, CHARACTER_BODY_2D_ID, CIRCLE_COLLIDER_2D_ID, ComponentValue,
        RIGID_BODY_2D_ID, TOP_DOWN_MOVEMENT_ID, descriptor,
    },
    editing::{EditCommand, EntityPropertyEdit},
};

use super::super::{InspectorEdit, SelectionView, matches_filter, section, trigger_connections};
use super::presence_edit;
use crate::editor::assets::AssetBrowser;

pub(super) fn contains(id: &str) -> bool {
    matches!(
        id,
        CHARACTER_BODY_2D_ID
            | RIGID_BODY_2D_ID
            | BOX_COLLIDER_2D_ID
            | CIRCLE_COLLIDER_2D_ID
            | TOP_DOWN_MOVEMENT_ID
    )
}

pub(super) fn description(id: &str) -> &'static str {
    match id {
        CHARACTER_BODY_2D_ID => "Makes this entity a movable character with a solid 2D collider.",
        RIGID_BODY_2D_ID => {
            "Simulates gravity and collisions on this entity during Play. Add a Box or Circle Collider 2D for its shape."
        }
        BOX_COLLIDER_2D_ID => "Adds a rectangular collision shape in the XY plane.",
        CIRCLE_COLLIDER_2D_ID => "Adds a circular collision shape in the XY plane.",
        TOP_DOWN_MOVEMENT_ID => {
            "Moves this entity's Character Body 2D with the project's Move actions."
        }
        _ => unreachable!("not a 2D component"),
    }
}

pub(super) fn add_conflict(selection: &SelectionView<'_>, id: &str) -> Option<&'static str> {
    if !contains(id) {
        return None;
    }
    let scene = selection.authored;
    if scene.terrain.is_some() {
        return Some(
            "Remove 3D terrain in Scene Settings → World and gameplay → Terrain before adding 2D physics.",
        );
    }
    if scene.character.is_some() || scene.navigation.is_some() || scene.duel.is_some() {
        return Some("Remove Character, Navigation, or Duel before adding 2D physics.");
    }
    if selection
        .entities
        .iter()
        .any(|entity| entity.components.rigid_body_2d_conflicts(id))
    {
        return Some(
            "Rigid Body 2D cannot share an entity with Character Body 2D or Top-Down Movement.",
        );
    }
    if id == RIGID_BODY_2D_ID && selection.entities.iter().any(|entity| is_sensor(entity)) {
        return Some("Turn off Sensor before adding Rigid Body 2D.");
    }
    selection
        .entities
        .iter()
        .any(|entity| entity.components.collider_2d_conflicts(id))
        .then_some("Remove the other 2D collider before adding this shape.")
}

pub(super) fn hint(entity: &Entity, id: &str) -> Option<&'static str> {
    let components = &entity.components;
    match id {
        CHARACTER_BODY_2D_ID if components.character_body_2d()?.enabled => {
            match components.collider_2d() {
                Some(collider) if !collider.sensor && components.top_down_movement().is_none() => {
                    Some("Add Top-Down Movement to use the project's Move actions.")
                }
                _ => None,
            }
        }
        BOX_COLLIDER_2D_ID | CIRCLE_COLLIDER_2D_ID if components.collider_2d()?.sensor => {
            Some("Reports overlaps without blocking movement.")
        }
        BOX_COLLIDER_2D_ID | CIRCLE_COLLIDER_2D_ID
            if components.rigid_body_2d().is_none()
                && components.character_body_2d().is_none()
                && components.top_down_movement().is_none() =>
        {
            Some("This collider is fixed. Add Rigid Body 2D to let gravity move it.")
        }
        _ => None,
    }
}

pub(in super::super) fn movement_setup(
    ui: &mut egui::Ui,
    filter: &str,
    selection: &SelectionView<'_>,
    editable: bool,
) -> Option<InspectorEdit> {
    if selection.entities.len() != 1
        || !matches_filter(
            filter,
            &[
                "top-down movement",
                "character body 2d",
                "rigid body 2d",
                "box collider 2d",
                "circle collider 2d",
                "sensor",
            ],
        )
    {
        return None;
    }

    let entity = selection.active;
    let components = &entity.components;
    let edit = match (components.character_body_2d(), components.collider_2d()) {
        (None, _) if components.top_down_movement().is_some() => {
            ui.weak("Top-Down Movement needs a Character Body 2D.");
            add_prerequisite(ui, selection, CHARACTER_BODY_2D_ID, editable)
        }
        (Some(body), _) if !body.enabled && components.top_down_movement().is_some() => {
            ui.weak("Character Body 2D is disabled.");
            ui.add_enabled(editable, egui::Button::new("Enable Character Body 2D"))
                .clicked()
                .then(|| {
                    selection.edit(EntityPropertyEdit::Component {
                        component: CHARACTER_BODY_2D_ID.to_owned(),
                        property: "enabled".to_owned(),
                        value: Some(ComponentValue::Bool(true)),
                    })
                })
        }
        (body, None)
            if body.is_some_and(|body| body.enabled) || components.rigid_body_2d().is_some() =>
        {
            if components.rigid_body_2d().is_some() {
                ui.weak("Rigid Body 2D needs a solid collider.");
            } else {
                ui.weak("Character Body 2D needs a solid collider.");
            }
            ui.horizontal_wrapped(|ui| {
                let rectangle = add_prerequisite(ui, selection, BOX_COLLIDER_2D_ID, editable);
                let circle = add_prerequisite(ui, selection, CIRCLE_COLLIDER_2D_ID, editable);
                rectangle.or(circle)
            })
            .inner
        }
        (Some(body), Some(collider)) if body.enabled && collider.sensor => {
            ui.weak("Turn off Sensor to make the collider solid.");
            None
        }
        _ => return None,
    };
    ui.separator();
    edit.map(InspectorEdit::Apply)
}

fn add_prerequisite(
    ui: &mut egui::Ui,
    selection: &SelectionView<'_>,
    id: &str,
    editable: bool,
) -> Option<EditCommand> {
    let label = descriptor(id).expect("registered 2D component").label;
    let conflict = if selection.active.components.get(id).is_some() {
        Some("An unavailable version uses this component ID.".to_owned())
    } else if let Some(reason) = add_conflict(selection, id) {
        Some(reason.to_owned())
    } else if editable && matches!(id, BOX_COLLIDER_2D_ID | CIRCLE_COLLIDER_2D_ID) {
        selection
            .authored
            .validate_default_collider_2d_placement(selection.active, id, |parent| {
                selection.entity(parent)
            })
            .err()
            .map(|error| format!("{error:#}"))
    } else {
        None
    };
    let response = ui.add_enabled(
        editable && conflict.is_none(),
        egui::Button::new(format!("Add {label}")),
    );
    if let Some(reason) = conflict {
        response.on_disabled_hover_text(reason);
        None
    } else {
        response
            .clicked()
            .then(|| presence_edit(selection, id, true))
    }
}

pub(super) fn is_sensor(entity: &Entity) -> bool {
    entity
        .components
        .collider_2d()
        .is_some_and(|collider| collider.sensor)
}

pub(super) fn matches_trigger_events(
    selection: &SelectionView<'_>,
    id: &str,
    label: &str,
    filter: &str,
) -> bool {
    matches!(id, BOX_COLLIDER_2D_ID | CIRCLE_COLLIDER_2D_ID)
        && selection.entities.len() == 1
        && is_sensor(selection.active)
        && matches_filter(
            filter,
            &[
                id,
                label,
                "trigger events",
                "sensor connections",
                "on enter entered",
                "on exit exited",
                "variable action once per play",
            ],
        )
}

pub(super) fn trigger_events(
    draft: &mut trigger_connections::Draft,
    ui: &mut egui::Ui,
    selection: &SelectionView<'_>,
    project: Option<&Project>,
    assets: Option<&AssetBrowser>,
    filter: &str,
    editable: bool,
) -> Option<InspectorEdit> {
    let source = selection
        .authored
        .sensor_connections
        .get(&selection.active.id)
        .map_or(&[][..], Vec::as_slice);
    draft.sync(selection, source);
    let values = trigger_connections::gameplay_values(selection, project);
    section(ui, filter, "Trigger events", |ui| {
        ui.add_enabled_ui(editable, |ui| {
            draft.controls(
                ui,
                &values,
                &[
                    CharacterTriggerPhase::Entered,
                    CharacterTriggerPhase::Exited,
                ],
                assets,
            )
        })
        .inner
        .map(|connections| {
            InspectorEdit::Apply(EditCommand::SetSensorConnections2d {
                scene: selection.scene.to_owned(),
                entity: selection.active.id.clone(),
                connections,
            })
        })
    })
}
