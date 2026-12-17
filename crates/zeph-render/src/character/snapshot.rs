use serde::Serialize;

use crate::EditorCamera;

use super::{
    CharacterScene, CharacterTriggerEvent, FootPlacementSnapshot, Locomotion, LocomotionSnapshot,
    RootMotionSnapshot, TrialSnapshot,
};

#[derive(Debug, Serialize)]
pub struct CharacterSnapshot<'a> {
    pub tick: u64,
    pub feet: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading_degrees: Option<f32>,
    pub velocity: [f32; 3],
    pub grounded: bool,
    pub ground: Option<&'a str>,
    pub ground_normal: [f32; 3],
    pub hit_ceiling: bool,
    pub camera_eye: [f32; 3],
    pub camera_target: [f32; 3],
    pub camera_distance: f32,
    pub camera_obstructed: bool,
    pub checkpoint: [f32; 3],
    pub last_interaction: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_shot: Option<bool>,
    #[cfg(feature = "luau")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scripted_shot: Option<&'a str>,
    pub respawns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial: Option<TrialSnapshot<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_motion: Option<RootMotionSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locomotion: Option<LocomotionSnapshot<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foot_placement: Option<&'a FootPlacementSnapshot>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub trigger_events: &'a [CharacterTriggerEvent],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlapping_triggers: Vec<&'a str>,
}

impl CharacterScene {
    pub fn snapshot(&self) -> CharacterSnapshot<'_> {
        let state = self.motor.state();
        let shot = self.shot_camera(1.0);
        CharacterSnapshot {
            tick: self.tick,
            feet: state.feet.to_array(),
            heading_degrees: self
                .facing_mode
                .uses_actor_heading()
                .then(|| self.heading_angle().to_degrees()),
            velocity: state.velocity.to_array(),
            grounded: state.grounded,
            ground: state.ground.and_then(|body| {
                self.terrain
                    .iter()
                    .find(|item| item.body == body)
                    .map(|item| item.name.as_str())
                    .or_else(|| (self.heightfield == Some(body)).then_some("terrain"))
                    .or_else(|| self.rigid_bodies.as_ref()?.entity_for_handle(body))
            }),
            ground_normal: state.ground_normal.to_array(),
            hit_ceiling: state.hit_ceiling,
            camera_eye: shot.map_or_else(|| self.camera.eye().to_array(), EditorCamera::eye),
            camera_target: shot
                .map_or_else(|| self.camera.target().to_array(), EditorCamera::target),
            camera_distance: shot.map_or_else(|| self.camera.distance(), EditorCamera::distance),
            camera_obstructed: shot.is_none() && self.camera.obstructed(),
            checkpoint: self.respawn.checkpoint().to_array(),
            last_interaction: self.last_interaction.map(|id| self.targets[id].id.as_str()),
            checkpoint_shot: self
                .checkpoint_shot
                .as_ref()
                .map(|shot| shot.active_at(self.tick)),
            #[cfg(feature = "luau")]
            scripted_shot: self
                .scripted_shots
                .active_at(self.tick)
                .map(|shot| shot.view.as_str()),
            respawns: self.respawns,
            trigger_events: self.triggers.events(),
            overlapping_triggers: self.triggers.overlapping(&self.trigger_areas),
            trial: self
                .trial
                .as_ref()
                .map(|trial| trial.snapshot(self.tick, self.aim())),
            root_motion: self.root_motion.as_ref().map(|root| {
                let mut snapshot = root.snapshot();
                snapshot.heading_degrees =
                    root.extract_yaw.then(|| self.heading_angle().to_degrees());
                snapshot
            }),
            locomotion: self.locomotion.as_ref().map(Locomotion::snapshot),
            foot_placement: self.foot_placement.as_ref().map(|feet| &feet.snapshot),
        }
    }
}
