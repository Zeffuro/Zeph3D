use eframe::egui;
use zeph_render::{
    Entity, EntityVisual,
    components::{
        BONE_TRIGGER_3D_ID, BOX_COLLIDER_3D_ID, BOX_TRIGGER_3D_ID, CHARACTER_MOTOR_3D_ID,
        MotorShape3d, RIGID_BODY_3D_ID,
    },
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
            "Move this actor along floors and slopes using a capsule or a world-aligned box. Connect movement and jump through a Gameplay State Machine."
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
            .or_else(|| entity.components.bone_trigger_3d_conflict(id))
            .or_else(|| entity.components.rigid_body_3d_conflict(id))
    }) {
        return Some(reason);
    }
    if id == BONE_TRIGGER_3D_ID {
        return selection.entities.iter().find_map(|entity| {
            if entity.visual.is_some()
                || entity.components.shared_visual_override().is_some()
                || entity.components.shared_visual_source().is_some()
            {
                return Some("Add Bone Trigger 3D to an empty entity.");
            }
            if entity
                .parent
                .as_deref()
                .and_then(|id| selection.entity(id))
                .is_none_or(|parent| {
                    !matches!(parent.visual, Some(EntityVisual::Skinned { .. }))
                        || parent.components.shared_visual_override().is_some()
                        || parent.components.shared_visual_source().is_some()
                })
            {
                return Some("Make the empty entity a direct child of a skinned visual.");
            }
            if selection
                .authored
                .character
                .as_ref()
                .is_some_and(|character| {
                    character.actor == entity.id
                        || character
                            .colliders
                            .iter()
                            .any(|collider| collider.entity == entity.id)
                })
            {
                return Some(
                    "Choose an entity without a Character Controller actor or scene collider.",
                );
            }
            None
        });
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

pub(super) fn motor_shapes(selection: &SelectionView<'_>) -> (bool, bool) {
    let mut capsule = false;
    let mut box_shape = false;
    for settings in selection
        .entities
        .iter()
        .filter_map(|entity| entity.components.character_motor_3d())
    {
        match settings.motor.shape {
            MotorShape3d::Capsule => capsule = true,
            MotorShape3d::Box { .. } => box_shape = true,
        }
    }
    (capsule, box_shape)
}

pub(super) fn hint(entity: &Entity, id: &str) -> Option<&'static str> {
    if id == CHARACTER_MOTOR_3D_ID
        && let Some(settings) = entity.components.character_motor_3d()
        && matches!(settings.motor.shape, MotorShape3d::Box { .. })
    {
        return Some("The box stays upright and aligned to the world axes as the visual turns.");
    }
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
