use anyhow::{Context, Result, ensure};
use eframe::egui;
use glam::{EulerRot, Vec3};
use zeph_render::{
    CameraDisplay, EditorCamera, Entity, EntityTransform, Scene, SceneCamera, SceneCameras,
    editing::EditCommand,
};

use super::{Change, camera_actions, lens, motion};
use crate::editor::{Editor, scene_tabs::available_id, workbench_inspector::property_section};

impl Editor {
    pub(in crate::editor) fn selected_placed_camera(&self) -> Option<&SceneCamera> {
        if self.entities.selection_count() != 1 {
            return None;
        }
        let entity = self.entities.selected()?;
        self.camera_scene()?
            .cameras
            .views
            .iter()
            .find(|camera| camera.attached_to.as_deref() == Some(entity))
    }

    pub(in crate::editor) fn can_add_placed_camera(&self) -> bool {
        self.camera_scene().is_some_and(|scene| {
            scene.supports_placed_cameras() && scene.cameras.views.len() < SceneCameras::MAX_VIEWS
        })
    }

    pub(in crate::editor) fn place_camera_at_view(
        &self,
        entity: &mut Entity,
    ) -> Result<EditCommand> {
        ensure!(
            self.can_add_placed_camera(),
            "Camera placement requires an entity scene with an available camera slot"
        );
        let scene = self.camera_scene().context("No scene is open")?;
        let camera = self
            .editor_camera()
            .context("This scene has no viewport camera")?;
        entity.transform = transform_at_view(scene, entity, camera)?;
        let mut cameras = scene.cameras.clone();
        cameras.views.push(SceneCamera {
            id: available_id(&entity.name, "camera", |id| cameras.find(id).is_some()),
            name: entity.name.clone(),
            pose: camera.pose(),
            attached_to: Some(entity.id.clone()),
            display: CameraDisplay::Scene,
        });
        Ok(EditCommand::SetSceneCameras {
            scene: self.selected.clone(),
            cameras,
        })
    }

    pub(in crate::editor) fn placed_camera_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(view) = self.selected_placed_camera() else {
            return;
        };
        let Some(scene) = self.camera_scene() else {
            return;
        };
        if !self.entities.matches_property(&[
            "camera lens projection perspective orthographic vertical fov height",
            "look through align to view play detach remove",
            "motion follow look at target damping path keys capture repeat scrub",
            "collision obstacle solid colliders layers mask probe radius pivot recovery spring arm",
            name(scene, view),
        ]) {
            return;
        }
        let searching = self.entities.searching_properties();
        let looking = self.preview_scene_camera() == Some(view);
        let editable = self.scene_navigation_enabled() && !self.has_gesture();
        let camera_id = view.id.clone();
        let capture = (!looking)
            .then(|| self.editor_camera().map(EditorCamera::pose))
            .flatten();
        let seconds = self.camera_scrub_seconds(&view.id);
        let layers = self.session.project().collision_layers();
        let response = ui.push_id((&self.selected, &view.id), |ui| {
            property_section(ui, "Camera", true, searching, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    let mut change = ui.horizontal_wrapped(|ui| camera_actions(ui, scene, view, looking)).inner;
                    if let Some(lens) = lens::settings(ui, view.pose) {
                        change = Some(Change::Lens(view.id.clone(), lens));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("Detach camera").on_hover_text("Keep its current view as a saved camera and leave the entity in place").clicked() {
                            change = Some(Change::Detach(view.id.clone()));
                        }
                        if ui.small_button("Remove camera").on_hover_text("Remove the camera and leave the entity in place").clicked() {
                            change = Some(Change::Remove(view.id.clone()));
                        }
                    });
                    let mut motion = motion::settings(ui, scene, view, capture, seconds, layers);
                    if change.is_some() {
                        motion.change = change;
                    }
                    motion
                }).inner
            }).unwrap_or_default()
        }).inner;
        if let Some(change) = response.change
            && let Err(error) = self.apply_camera_settings(change, "")
        {
            self.error = Some(format!("Camera: {error:#}"));
            return;
        }
        if let Some(seconds) = response.scrub {
            self.scrub_scene_camera(camera_id, seconds);
        }
    }
}

pub(super) fn transform_at_view(
    scene: &Scene,
    entity: &Entity,
    camera: EditorCamera,
) -> Result<EntityTransform> {
    let mut eye = Vec3::from_array(camera.eye());
    let mut rotation = camera.rotation();
    if let Some(parent) = entity.parent.as_deref() {
        let entities = scene.entities().context("No entity scene")?;
        let parent_world = entities
            .world_transforms(parent)?
            .context("Unknown camera parent")?
            .world;
        let (_, parent_rotation) = entities
            .world_rigid_transform(parent)?
            .context("Unknown camera parent")?;
        eye = parent_world.inverse().transform_point3(eye);
        rotation = parent_rotation.conjugate() * rotation;
    }
    ensure!(
        eye.is_finite() && rotation.is_finite(),
        "The camera pose cannot be represented under this parent"
    );
    let (x, y, z) = rotation.normalize().to_euler(EulerRot::XYZ);
    Ok(EntityTransform {
        translation: eye.to_array(),
        rotation_degrees: [x, y, z].map(f32::to_degrees),
        ..entity.transform
    })
}

pub(in crate::editor) fn name<'a>(scene: &'a Scene, view: &'a SceneCamera) -> &'a str {
    view.attached_to
        .as_deref()
        .and_then(|id| {
            scene
                .entities()?
                .entities
                .iter()
                .find(|entity| entity.id == id)
        })
        .map_or(&view.name, |entity| &entity.name)
}

#[cfg(test)]
mod tests;
