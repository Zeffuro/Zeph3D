use eframe::egui;
use zeph_render::{
    Entity,
    components::{BOX_COLLIDER_3D_ID, BOX_TRIGGER_3D_ID, CHARACTER_MOTOR_3D_ID, RIGID_BODY_3D_ID},
};

use super::super::{InspectorEdit, SelectionView, matches_filter};
use super::presence_edit;

pub(super) fn contains(id: &str) -> bool {
    matches!(
        id,
        BOX_COLLIDER_3D_ID | BOX_TRIGGER_3D_ID | CHARACTER_MOTOR_3D_ID | RIGID_BODY_3D_ID
    )
}

pub(super) fn description(id: &str) -> &'static str {
    match id {
        BOX_COLLIDER_3D_ID => "Adds a solid box. The entity's scale sets the box half extents.",
        BOX_TRIGGER_3D_ID => {
            "Detects characters inside a box. The entity's scale sets the box half extents."
        }
        CHARACTER_MOTOR_3D_ID => {
            "Move this actor along floors and slopes from a Gameplay State Machine. Jump starts disabled and can be requested on state entry."
        }
        RIGID_BODY_3D_ID => {
            "Simulates gravity and collisions during Play. Add a Box Collider 3D for its shape."
        }
        _ => unreachable!("not a 3D physics component"),
    }
}

pub(super) fn add_conflict(selection: &SelectionView<'_>, id: &str) -> Option<&'static str> {
    if let Some(reason) = selection.entities.iter().find_map(|entity| {
        entity
            .components
            .box_trigger_3d_conflict(id)
            .or_else(|| entity.components.rigid_body_3d_conflict(id))
    }) {
        return Some(reason);
    }
    if !contains(id) {
        return None;
    }
    for entity in &selection.entities {
        let components = &entity.components;
        if selection
            .authored
            .character
            .as_ref()
            .is_some_and(|settings| {
                settings.actor == entity.id
                    || settings
                        .colliders
                        .iter()
                        .any(|collider| collider.entity == entity.id)
            })
        {
            return Some("This entity already belongs to the scene's Character Controller.");
        }
        if (id == BOX_COLLIDER_3D_ID && components.character_motor_3d().is_some())
            || (id == CHARACTER_MOTOR_3D_ID && components.has_box_collider_3d())
        {
            return Some("Use separate entities for the motor and the solid surface.");
        }
        if let Some(reason) = selection.authored.spatial_physics_movement_conflict(entity) {
            return Some(reason);
        }
        let completes_body = (id == RIGID_BODY_3D_ID && components.has_box_collider_3d())
            || (id == BOX_COLLIDER_3D_ID && components.rigid_body_3d().is_some());
        let conflict = if completes_body {
            selection.rigid_body_activation_conflict(entity)
        } else if id != RIGID_BODY_3D_ID {
            selection
                .authored
                .spatial_physics_ancestor_conflict(entity, |parent| selection.entity(parent))
        } else {
            None
        };
        if let Some(reason) = conflict {
            return Some(reason);
        }
    }
    None
}

pub(super) fn hint(entity: &Entity, id: &str) -> Option<&'static str> {
    (id == BOX_COLLIDER_3D_ID && entity.components.rigid_body_3d().is_none())
        .then_some("This collider is fixed. Add Rigid Body 3D to let gravity move it.")
}

pub(in super::super) fn rigid_body_setup(
    ui: &mut egui::Ui,
    filter: &str,
    selection: &SelectionView<'_>,
    editable: bool,
) -> Option<InspectorEdit> {
    let components = &selection.active.components;
    if selection.entities.len() != 1
        || components.rigid_body_3d().is_none()
        || components.has_box_collider_3d()
        || !matches_filter(filter, &["rigid body 3d", "box collider 3d"])
    {
        return None;
    }
    ui.weak("Rigid Body 3D needs a Box Collider 3D.");
    let conflict = if components.get(BOX_COLLIDER_3D_ID).is_some() {
        Some("An unavailable version uses this component ID.")
    } else {
        add_conflict(selection, BOX_COLLIDER_3D_ID)
    };
    let response = ui.add_enabled(
        editable && conflict.is_none(),
        egui::Button::new("Add Box Collider 3D"),
    );
    let response = match conflict {
        Some(reason) => {
            ui.weak(reason);
            response.on_disabled_hover_text(reason)
        }
        None => response,
    };
    ui.separator();
    response
        .clicked()
        .then(|| InspectorEdit::Apply(presence_edit(selection, BOX_COLLIDER_3D_ID, true)))
}
