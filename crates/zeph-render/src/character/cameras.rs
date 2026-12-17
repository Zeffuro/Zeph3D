use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use zeph_gameplay::character::{CameraPerspective, CameraRigConfig};

use super::CharacterSettings;
use crate::EntityScene;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FirstPersonCameraSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<String>,
    pub eye_height: f32,
    pub pivot_offset: [f32; 2],
    pub pitch: f32,
    pub yaw: f32,
    pub pitch_limits: [f32; 2],
    pub sensitivity: f32,
    pub capture_on_drag: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_capture: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interpolate_movement: bool,
}

impl FirstPersonCameraSettings {
    fn from_camera(camera: CameraRigConfig, pivot: Option<String>) -> Self {
        Self {
            pivot,
            eye_height: camera.target_height,
            pivot_offset: camera.look.pivot_offset,
            pitch: camera.pitch,
            yaw: camera.yaw,
            pitch_limits: camera.look.pitch_limits,
            sensitivity: camera.look.sensitivity,
            capture_on_drag: camera.look.capture_on_drag,
            auto_capture: camera.look.auto_capture,
            interpolate_movement: camera.look.interpolate_movement,
        }
    }

    fn apply(&self, camera: &mut CameraRigConfig) {
        camera.target_height = self.eye_height;
        camera.look.pivot_offset = self.pivot_offset;
        camera.pitch = self.pitch;
        camera.yaw = self.yaw;
        camera.look.pitch_limits = self.pitch_limits;
        camera.look.sensitivity = self.sensitivity;
        camera.look.capture_on_drag = self.capture_on_drag;
        camera.look.auto_capture = self.auto_capture;
        camera.look.interpolate_movement = self.interpolate_movement;
    }
}

impl super::CharacterScene {
    pub(crate) fn set_live_fraction(&mut self, fraction: Option<f32>) {
        // Resuming can rewind the clock fraction without a new movement tick.
        self.live_fraction = fraction.map(|alpha| alpha.max(self.live_fraction.unwrap_or(0.0)));
    }

    pub(crate) fn display_camera(&self) -> super::CameraRig {
        let mut rig = self.camera;
        if let Some(alpha) = self.live_fraction
            && rig.config().look.perspective == CameraPerspective::FirstPerson
            && !self.locks_camera_input()
        {
            // Preview unconsumed mouse input without advancing the simulation or replay.
            let feet = if rig.config().look.interpolate_movement {
                self.previous_feet.lerp(self.position(), alpha)
            } else {
                self.position()
            };
            let step = rig.step(feet, self.orbit, 1.0 / super::FIXED_HZ as f32, |_| {
                Ok::<_, ()>(None)
            });
            if step.is_err() {
                return self.camera;
            }
        }
        rig
    }
}

impl CharacterSettings {
    pub fn authored_camera(
        &self,
        perspective: CameraPerspective,
    ) -> (CameraRigConfig, Option<&str>) {
        let mut camera = self.camera;
        camera.look.perspective = perspective;
        let mut pivot = self.camera_pivot.as_deref();
        if perspective == CameraPerspective::FirstPerson
            && let Some(first) = &self.first_person_camera
        {
            first.apply(&mut camera);
            pivot = first.pivot.as_deref();
        }
        (camera, pivot)
    }

    pub fn set_authored_camera(&mut self, camera: CameraRigConfig, pivot: Option<String>) {
        let perspective = camera.look.perspective;
        let (previous, previous_pivot) = self.authored_camera(perspective);
        if previous != camera || previous_pivot != pivot.as_deref() {
            match perspective {
                CameraPerspective::FirstPerson => {
                    self.first_person_camera = Some(Box::new(
                        FirstPersonCameraSettings::from_camera(camera, pivot),
                    ));
                }
                CameraPerspective::ThirdPerson => {
                    if self.first_person_camera.is_none() {
                        let first = FirstPersonCameraSettings::from_camera(
                            self.camera,
                            self.camera_pivot.clone(),
                        );
                        let mut inherited = camera;
                        first.apply(&mut inherited);
                        if inherited != camera || pivot != first.pivot {
                            self.first_person_camera = Some(Box::new(first));
                        }
                    }
                    self.camera = camera;
                    self.camera_pivot = pivot;
                }
            }
        }
        self.camera.look.perspective = perspective;
    }

    pub fn is_camera_pivot(&self, entity: &str) -> bool {
        self.camera_pivot.as_deref() == Some(entity)
            || self
                .first_person_camera
                .as_ref()
                .and_then(|first| first.pivot.as_deref())
                == Some(entity)
    }

    pub fn clear_camera_pivots(&mut self, scene: &EntityScene) {
        self.detach_camera_pivots(scene, |_| true);
    }

    pub(crate) fn detach_camera_pivot(&mut self, scene: &EntityScene, entity: &str) {
        self.detach_camera_pivots(scene, |pivot| pivot == entity);
    }

    fn detach_camera_pivots(&mut self, scene: &EntityScene, remove: impl Fn(&str) -> bool) {
        if let Some(pivot) = self.camera_pivot.as_deref().filter(|&pivot| remove(pivot)) {
            if let Some(offset) = self.pivot_translation(scene, pivot) {
                translate_pivot(&mut self.camera, offset);
            }
            self.camera_pivot = None;
        }
        let (mut first, pivot) = self.authored_camera(CameraPerspective::FirstPerson);
        if self.first_person_camera.is_some()
            && let Some(pivot) = pivot.filter(|&pivot| remove(pivot))
        {
            if let Some(offset) = self.pivot_translation(scene, pivot) {
                translate_pivot(&mut first, offset);
            }
            self.first_person_camera = Some(Box::new(FirstPersonCameraSettings::from_camera(
                first, None,
            )));
        }
    }

    pub(crate) fn camera_config(&self, scene: &EntityScene) -> Result<CameraRigConfig> {
        self.resolve_camera(scene, self.camera.look.perspective)
    }

    pub(super) fn validate_cameras(&self, scene: &EntityScene) -> Result<()> {
        self.camera_config(scene)?;
        if self.first_person_camera.is_some() {
            let inactive = match self.camera.look.perspective {
                CameraPerspective::FirstPerson => CameraPerspective::ThirdPerson,
                CameraPerspective::ThirdPerson => CameraPerspective::FirstPerson,
            };
            self.resolve_camera(scene, inactive)?;
        }
        Ok(())
    }

    fn resolve_camera(
        &self,
        scene: &EntityScene,
        perspective: CameraPerspective,
    ) -> Result<CameraRigConfig> {
        let (mut camera, pivot) = self.authored_camera(perspective);
        if let Some(pivot) = pivot {
            let offset = self
                .pivot_translation(scene, pivot)
                .context("Camera pivot must be a direct child of the character actor")?;
            translate_pivot(&mut camera, offset);
        }
        camera.validate()?;
        Ok(camera)
    }

    fn pivot_translation(&self, scene: &EntityScene, pivot: &str) -> Option<[f32; 3]> {
        scene
            .entities
            .iter()
            .find(|entity| {
                entity.id == pivot && entity.parent.as_deref() == Some(self.actor.as_str())
            })
            .map(|entity| entity.transform.translation)
    }
}

fn translate_pivot(camera: &mut CameraRigConfig, [right, height, back]: [f32; 3]) {
    camera.target_height += height;
    camera.look.pivot_offset[0] += right;
    camera.look.pivot_offset[1] -= back;
}
