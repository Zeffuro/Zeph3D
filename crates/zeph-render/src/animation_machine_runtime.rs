use std::collections::BTreeMap;

use anyhow::Result;
use serde::Serialize;
use zeph_asset::SkinAsset;
use zeph_gameplay::GameplayValue;
use zeph_input::PlayerActions;
use zeph_scene::Runtime;

use crate::animation_machine::{
    AnimationControllerSample, AnimationMachinePose, AnimationMachineSnapshot, AnimationState,
    AnimationStateMachine, Animator,
};
use crate::{EntityScene, SpriteAnimation};

#[cfg(test)]
mod tests;

pub(crate) fn resolve(skin: &SkinAsset, machine: &AnimationStateMachine) -> Result<Animator> {
    Animator::new(machine, |name| {
        let mut matches = skin
            .clips()
            .iter()
            .enumerate()
            .filter(|(index, _)| skin.clip_name(*index) == Some(name));
        let (index, clip) = matches.next()?;
        matches.next().is_none().then_some((index, clip.duration))
    })
}

pub(crate) fn resolve_sprite(
    animation: &SpriteAnimation,
    machine: Option<&AnimationStateMachine>,
) -> Result<Animator> {
    let default;
    let machine = if let Some(machine) = machine {
        machine
    } else {
        default = AnimationStateMachine {
            initial: animation.initial.clone(),
            states: vec![AnimationState {
                name: animation.initial.clone(),
                clip: animation.initial.clone(),
                looping: true,
                playback_speed: 1.0,
            }],
            transitions: Vec::new(),
        };
        &default
    };
    Animator::new(machine, |name| {
        let (index, clip) = animation
            .clips
            .iter()
            .enumerate()
            .find(|(_, clip)| clip.name == name)?;
        Some((index, clip.duration()))
    })
}

#[derive(Clone, Copy)]
pub(crate) enum AnimationTarget {
    Skin(u32),
    Sprite(u32),
}

#[derive(Default)]
pub(crate) struct AnimationMachines {
    entries: Vec<Entry>,
}

struct Entry {
    target: AnimationTarget,
    entity: String,
    animator: Animator,
    controller: Controller,
    motion: Option<AnimationControllerSample>,
}

#[derive(Default)]
enum Controller {
    #[default]
    None,
    Player,
    Spatial(String),
    Planar(String),
}

impl AnimationMachines {
    pub(crate) fn add(&mut self, target: AnimationTarget, entity: &str, animator: Animator) {
        self.entries.push(Entry {
            target,
            entity: entity.to_owned(),
            animator,
            controller: Controller::None,
            motion: None,
        });
    }

    pub(crate) fn append(&mut self, mut other: Self) {
        self.entries.append(&mut other.entries);
    }

    pub(crate) fn install(mut self, runtime: &mut Runtime, scene: &EntityScene) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let mut controlled = scene.animation_controller_resolver();
        let mut planar_controller = scene.animation_2d_controller_resolver();
        for entry in &mut self.entries {
            let planar = match entry.target {
                AnimationTarget::Sprite(_) => planar_controller(&entry.entity),
                AnimationTarget::Skin(_) => None,
            };
            entry.controller = match (planar, controlled(&entry.entity)) {
                (Some(body), _) => Controller::Planar(body.to_owned()),
                (_, Some(body))
                    if scene
                        .character
                        .as_ref()
                        .is_some_and(|settings| settings.actor == body) =>
                {
                    Controller::Player
                }
                (_, Some(body)) => Controller::Spatial(body.to_owned()),
                _ => Controller::None,
            };
        }
        runtime.track_fixed_gameplay("animation state machines", self, Self::step);
        true
    }

    pub(crate) fn sample_controllers(
        &mut self,
        player: Option<AnimationControllerSample>,
        spatial: impl Fn(&str) -> Option<AnimationControllerSample>,
        planar_speed: impl Fn(&str) -> Option<f32>,
    ) {
        for entry in &mut self.entries {
            entry.motion = match &entry.controller {
                Controller::None => None,
                Controller::Player => player,
                Controller::Spatial(body) => spatial(body),
                Controller::Planar(body) => {
                    planar_speed(body).map(|speed| AnimationControllerSample::Planar { speed })
                }
            };
        }
    }

    fn step(&mut self, dt: f32, actions: &PlayerActions, values: &BTreeMap<String, GameplayValue>) {
        for entry in &mut self.entries {
            entry.animator.step(
                dt,
                |action| actions.pressed(action),
                |name| values.get(name),
                entry.motion,
            );
        }
    }

    pub(crate) fn poses(
        &self,
    ) -> impl Iterator<Item = (AnimationTarget, AnimationMachinePose)> + '_ {
        self.entries
            .iter()
            .map(|entry| (entry.target, entry.animator.pose()))
    }

    pub(crate) fn state(&self, entity: &str) -> Option<(String, f32)> {
        let entry = self.entries.iter().find(|entry| entry.entity == entity)?;
        let state = entry.animator.snapshot();
        Some((state.state.to_owned(), state.seconds))
    }

    pub(crate) fn report(&self) -> Result<serde_json::Value> {
        #[derive(Serialize)]
        struct Row<'a> {
            entity: &'a str,
            #[serde(flatten)]
            snapshot: AnimationMachineSnapshot<'a>,
        }
        let rows = self
            .entries
            .iter()
            .map(|entry| Row {
                entity: &entry.entity,
                snapshot: entry.animator.snapshot(),
            })
            .collect::<Vec<_>>();
        Ok(serde_json::to_value(rows)?)
    }
}
