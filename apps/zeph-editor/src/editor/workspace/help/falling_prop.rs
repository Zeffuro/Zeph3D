use super::{Destination, Editor, Panel, scene_entities};
use crate::editor::entities::RigidBody3dTarget;

pub(super) fn destination(editor: &Editor) -> (Destination, Option<&'static str>) {
    let Some(scene) = scene_entities(&editor.session, &editor.selected) else {
        return (
            Destination::Panel(Panel::Project),
            Some("Open a 3D entity scene, such as a scene from Blank 3D."),
        );
    };
    if editor.ui_inspector_active() {
        return (
            Destination::Panel(Panel::Hierarchy),
            Some("Select a scene prop in the Hierarchy to switch from the UI Inspector."),
        );
    }
    match editor
        .entities
        .rigid_body_3d_target(&editor.selected, scene)
    {
        Ok(RigidBody3dTarget::Add) => (Destination::AddRigidBody3d, None),
        Ok(RigidBody3dTarget::Existing { shape_conflict }) => {
            (Destination::InspectRigidBody3d, shape_conflict)
        }
        Err(reason) => (Destination::Panel(Panel::Hierarchy), Some(reason)),
    }
}

#[cfg(test)]
mod tests;
