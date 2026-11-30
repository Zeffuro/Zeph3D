use std::collections::HashMap;

use glam::Vec3;
use zeph_scene::{CameraRequest, EntityId, Runtime};

use crate::{SceneCameras, camera::ShotCamera};

use super::{CharacterScene, CheckpointShot};

#[derive(Default)]
pub(super) struct ScriptedShots {
    views: HashMap<String, ShotCamera>,
    shot: Option<ScriptedShot>,
}

pub(super) struct ScriptedShot {
    pub(super) view: String,
    pub(super) playback: CheckpointShot,
}

impl ScriptedShots {
    pub(super) fn enabled(&self) -> bool {
        !self.views.is_empty()
    }

    pub(super) fn active_at(&self, tick: u64) -> Option<&ScriptedShot> {
        self.shot
            .as_ref()
            .filter(|shot| shot.playback.active_at(tick))
    }

    pub(super) fn clear(&mut self) {
        self.shot = None;
    }
}

impl CharacterScene {
    pub(crate) fn configure_script_cameras(
        &mut self,
        cameras: &SceneCameras,
        entities: &HashMap<EntityId, String>,
        runtime: &mut Runtime,
    ) {
        self.scripted_shots.views = cameras
            .shot_views()
            .map(|view| (view.id.clone(), cameras.shot_camera(view)))
            .collect();
        let views = self.scripted_shots.views.keys().cloned().collect();
        let targets = entities
            .iter()
            .filter(|(id, _)| **id != self.actor)
            .map(|(&id, name)| (name.clone(), id))
            .collect();
        runtime.configure_script_camera(views, targets);
    }

    pub(super) fn apply_script_camera_request(
        &mut self,
        runtime: &mut Runtime,
        tick: u64,
        reset: bool,
    ) -> Option<Vec3> {
        if !self.scripted_shots.enabled() {
            return None;
        }
        if self.scripted_shots.active_at(tick).is_none() {
            self.scripted_shots.clear();
        }
        let request = runtime.take_script_camera_command()?;
        if reset {
            return None;
        }
        match request {
            CameraRequest::Play {
                view,
                hold_ticks,
                return_ticks,
                face,
            } if self.shot_at(tick).is_none() => {
                let camera = self.scripted_shots.views.get(&view)?.clone();
                let mut playback = CheckpointShot::scripted(camera, hold_ticks, return_ticks);
                playback.start(tick);
                self.scripted_shots.shot = Some(ScriptedShot { view, playback });
                let target = face.and_then(|id| runtime.fixed_rigid_transform(id));
                target.map(|(position, _)| position)
            }
            CameraRequest::Return => {
                if let Some(shot) = &mut self.scripted_shots.shot {
                    shot.playback.return_now(tick);
                }
                None
            }
            CameraRequest::Play { .. } => None,
        }
    }
}
