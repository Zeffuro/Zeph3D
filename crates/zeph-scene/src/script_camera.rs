use std::collections::HashMap;

use zeph_luau::CameraCommand;

use crate::{EntityId, Runtime, script_state::ScriptState};

#[derive(Debug, PartialEq, Eq)]
pub enum CameraRequest {
    Play {
        view: String,
        hold_ticks: u16,
        return_ticks: u16,
        face: Option<EntityId>,
    },
    Return,
}

pub(super) struct ScriptCamera {
    pub views: Vec<String>,
    pub targets: HashMap<String, EntityId>,
    pub active: bool,
    pub scripted: bool,
    pub accepts_requests: bool,
    pub pending: Option<CameraRequest>,
}

impl ScriptCamera {
    pub fn capture(&mut self, command: CameraCommand) {
        debug_assert!(self.pending.is_none());
        self.pending = Some(match command {
            CameraCommand::Play {
                view,
                hold_ticks,
                return_ticks,
                face,
            } => CameraRequest::Play {
                view,
                hold_ticks,
                return_ticks,
                face: face.map(|name| self.targets[&name]),
            },
            CameraCommand::Return => CameraRequest::Return,
        });
    }
}

impl Runtime {
    pub fn configure_script_camera(
        &mut self,
        views: Vec<String>,
        targets: HashMap<String, EntityId>,
    ) {
        self.ensure_script_state();
        self.resources.get_mut::<ScriptState>().unwrap().camera = Some(ScriptCamera {
            views,
            targets,
            active: false,
            scripted: false,
            accepts_requests: true,
            pending: None,
        });
    }

    pub fn set_script_camera_status(
        &mut self,
        active: bool,
        scripted: bool,
        accepts_requests: bool,
    ) {
        if let Some(mut state) = self.resources.get_mut::<ScriptState>()
            && let Some(camera) = &mut state.camera
        {
            camera.active = active;
            camera.scripted = scripted;
            camera.accepts_requests = accepts_requests;
        }
    }

    pub fn take_script_camera_command(&mut self) -> Option<CameraRequest> {
        self.resources
            .get_mut::<ScriptState>()?
            .camera
            .as_mut()?
            .pending
            .take()
    }

    pub fn script_camera_enabled(&self) -> bool {
        self.resources
            .get::<ScriptState>()
            .is_some_and(|state| state.camera.is_some())
    }
}

#[cfg(test)]
mod tests;
