use std::{collections::BTreeMap, mem::discriminant};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_gameplay::{GameplayValue, valid_gameplay_reference};
use zeph_input::{Action, ActionMap};

mod conditions;
#[cfg(test)]
mod tests;

pub(crate) use conditions::AnimationControllerSample;
use conditions::ConditionFrame;
pub use conditions::{AnimationControllerSpeed, AnimationSpeedComparison};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationStateMachine {
    pub initial: String,
    pub states: Vec<AnimationState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<AnimationTransition>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationState {
    pub name: String,
    pub clip: String,
    pub looping: bool,
    #[serde(
        default = "normal_playback_speed",
        skip_serializing_if = "is_normal_playback_speed"
    )]
    pub playback_speed: f32,
}

fn normal_playback_speed() -> f32 {
    1.0
}

fn is_normal_playback_speed(speed: &f32) -> bool {
    *speed == normal_playback_speed()
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationTransition {
    pub from: String,
    pub to: String,
    pub when: AnimationCondition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<AnimationCondition>,
    #[serde(default)]
    pub blend_seconds: f32,
}

impl AnimationTransition {
    fn conditions(&self) -> impl Iterator<Item = &AnimationCondition> {
        std::iter::once(&self.when).chain(&self.also)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnimationCondition {
    Pressed {
        action: Action,
    },
    Equals {
        variable: String,
        value: GameplayValue,
    },
    ControllerGrounded {
        grounded: bool,
    },
    ControllerAirborneOutsideStep,
    ControllerSpeed {
        speed: AnimationControllerSpeed,
        comparison: AnimationSpeedComparison,
        meters_per_second: f32,
    },
    Finished,
}

impl AnimationStateMachine {
    pub fn validate(&self) -> Result<()> {
        self.validated_indices().map(|_| ())
    }

    pub fn validate_values(&self, declarations: &BTreeMap<String, GameplayValue>) -> Result<()> {
        for (variable, value) in self.value_references() {
            validate_reference(variable, value, declarations.get(variable))?;
        }
        Ok(())
    }

    pub(crate) fn value_references(&self) -> impl Iterator<Item = (&str, &GameplayValue)> {
        self.transitions
            .iter()
            .flat_map(AnimationTransition::conditions)
            .filter_map(|condition| match condition {
                AnimationCondition::Equals { variable, value } => Some((variable.as_str(), value)),
                _ => None,
            })
    }

    pub(crate) fn validate_game_defaults(
        &self,
        defaults: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        for (variable, value) in self.value_references() {
            if let Some(name) = variable.strip_prefix(zeph_gameplay::GAME_VARIABLE_PREFIX) {
                validate_reference(variable, value, defaults.get(name))?;
            }
        }
        Ok(())
    }

    pub fn validate_actions(&self, action_map: &ActionMap) -> Result<()> {
        for condition in self
            .transitions
            .iter()
            .flat_map(AnimationTransition::conditions)
        {
            if let AnimationCondition::Pressed {
                action: Action::Named(name),
            } = *condition
            {
                ensure!(
                    action_map.named_actions.contains(&name),
                    "animation transition references undeclared action {name:?}"
                );
            }
        }
        Ok(())
    }

    fn validated_indices(&self) -> Result<BTreeMap<&str, usize>> {
        let mut indices = BTreeMap::new();
        for (index, state) in self.states.iter().enumerate() {
            ensure!(
                valid_display_name(&state.name),
                "animation state name must be nonblank and contain no control characters"
            );
            ensure!(
                valid_clip_name(&state.clip),
                "animation state {:?} requires a valid named clip",
                state.name
            );
            ensure!(
                state.playback_speed.is_finite() && state.playback_speed > 0.0,
                "animation state {:?} playback speed must be finite and positive",
                state.name
            );
            ensure!(
                indices.insert(state.name.as_str(), index).is_none(),
                "duplicate animation state {:?}",
                state.name
            );
        }
        ensure!(
            indices.contains_key(self.initial.as_str()),
            "initial animation state {:?} is missing",
            self.initial
        );
        for transition in &self.transitions {
            let &source = indices.get(transition.from.as_str()).with_context(|| {
                format!(
                    "animation transition source {:?} is missing",
                    transition.from
                )
            })?;
            ensure!(
                indices.contains_key(transition.to.as_str()),
                "animation transition destination {:?} is missing",
                transition.to
            );
            ensure!(
                transition.blend_seconds.is_finite() && transition.blend_seconds >= 0.0,
                "animation transition blend duration must be finite and nonnegative"
            );
            for condition in transition.conditions() {
                match condition {
                    AnimationCondition::Pressed { .. }
                    | AnimationCondition::ControllerGrounded { .. }
                    | AnimationCondition::ControllerAirborneOutsideStep => {}
                    AnimationCondition::Equals { variable, value } => ensure!(
                        valid_gameplay_reference(variable.as_bytes()) && value.is_valid(),
                        "animation transition has an invalid gameplay operand for {variable:?}"
                    ),
                    AnimationCondition::ControllerSpeed {
                        speed,
                        meters_per_second,
                        ..
                    } => ensure!(
                        meters_per_second.is_finite()
                            && (*speed == AnimationControllerSpeed::Vertical
                                || *meters_per_second >= 0.0),
                        "animation transition speed threshold must be finite, and horizontal thresholds must be nonnegative"
                    ),
                    AnimationCondition::Finished => ensure!(
                        !self.states[source].looping,
                        "animation state {:?} must be nonlooping to use a Finished transition",
                        transition.from
                    ),
                }
            }
        }
        Ok(indices)
    }
}

fn valid_display_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(char::is_control)
}

pub(crate) fn valid_clip_name(name: &str) -> bool {
    valid_display_name(name) && name.len() <= 255
}

fn validate_reference(
    variable: &str,
    value: &GameplayValue,
    declared: Option<&GameplayValue>,
) -> Result<()> {
    let declared = declared.with_context(|| {
        format!("animation transition references unknown gameplay variable {variable:?}")
    })?;
    ensure!(
        discriminant(value) == discriminant(declared) && value.is_valid(),
        "animation transition for {variable:?} requires a valid {} operand",
        declared.type_label()
    );
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct AnimationMachinePose {
    pub current: AnimationMachineClip,
    pub previous: Option<AnimationMachineClip>,
    pub weight: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct AnimationMachineClip {
    pub clip: usize,
    pub seconds: f32,
    pub looping: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct AnimationMachineSnapshot<'a> {
    pub state: &'a str,
    pub seconds: f32,
    pub previous: Option<&'a str>,
    pub blend: f32,
}

struct State {
    name: String,
    clip: usize,
    duration: f32,
    looping: bool,
    playback_speed: f64,
    transitions: Vec<Transition>,
}

struct Transition {
    to: usize,
    conditions: Vec<AnimationCondition>,
    uses_press: bool,
    blend_seconds: f64,
}

#[derive(Clone, Copy)]
struct Playback {
    state: usize,
    seconds: f64,
}

impl Playback {
    fn new(state: usize) -> Self {
        Self {
            state,
            seconds: 0.0,
        }
    }

    fn advance(&mut self, state: &State, dt: f64) {
        let duration = f64::from(state.duration);
        let advance = dt * state.playback_speed;
        self.seconds = if state.looping {
            (self.seconds + advance.rem_euclid(duration)).rem_euclid(duration)
        } else {
            (self.seconds + advance).min(duration)
        };
    }

    fn pose(self, state: &State) -> AnimationMachineClip {
        let seconds = self.seconds as f32;
        AnimationMachineClip {
            clip: state.clip,
            seconds: if state.looping {
                seconds.min(state.duration.next_down())
            } else {
                seconds
            },
            looping: state.looping,
        }
    }
}

struct Blend {
    previous: Playback,
    elapsed: f64,
    duration: f64,
    pending_press: Option<usize>,
}

pub(crate) struct Animator {
    states: Vec<State>,
    current: Playback,
    blend: Option<Blend>,
}

impl Animator {
    pub(crate) fn new(
        machine: &AnimationStateMachine,
        mut resolve: impl FnMut(&str) -> Option<(usize, f32)>,
    ) -> Result<Self> {
        let indices = machine.validated_indices()?;
        let mut states = Vec::with_capacity(machine.states.len());
        for state in &machine.states {
            let (clip, duration) = resolve(&state.clip).with_context(|| {
                format!(
                    "animation state {:?} has a missing or ambiguous clip {:?}",
                    state.name, state.clip
                )
            })?;
            ensure!(
                duration.is_finite() && duration > 0.0,
                "animation clip {:?} duration must be finite and positive",
                state.clip
            );
            states.push(State {
                name: state.name.clone(),
                clip,
                duration,
                looping: state.looping,
                playback_speed: f64::from(state.playback_speed),
                transitions: Vec::new(),
            });
        }
        for transition in &machine.transitions {
            states[indices[transition.from.as_str()]]
                .transitions
                .push(Transition {
                    to: indices[transition.to.as_str()],
                    conditions: transition.conditions().cloned().collect(),
                    uses_press: transition
                        .conditions()
                        .any(|condition| matches!(condition, AnimationCondition::Pressed { .. })),
                    blend_seconds: f64::from(transition.blend_seconds),
                });
        }
        Ok(Self {
            states,
            current: Playback::new(indices[machine.initial.as_str()]),
            blend: None,
        })
    }

    pub(crate) fn step<'v>(
        &mut self,
        dt: f32,
        pressed: impl Fn(Action) -> bool,
        value: impl Fn(&str) -> Option<&'v GameplayValue>,
        controller: Option<AnimationControllerSample>,
    ) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let dt = f64::from(dt);
        let state = &self.states[self.current.state];
        self.current.advance(state, dt);
        let frame = ConditionFrame {
            pressed,
            value,
            controller,
            finished: self.current.seconds >= f64::from(state.duration),
        };
        let mut pending_press = None;
        if let Some(blend) = &mut self.blend {
            blend
                .previous
                .advance(&self.states[blend.previous.state], dt);
            blend.elapsed += dt;
            pending_press = blend
                .pending_press
                .filter(|&index| frame.matches(&state.transitions[index].conditions, true));
            if blend.elapsed < blend.duration {
                blend.pending_press = state
                    .transitions
                    .iter()
                    .take(pending_press.unwrap_or(state.transitions.len()))
                    .position(|transition| {
                        transition.uses_press && frame.matches(&transition.conditions, false)
                    })
                    .or(pending_press);
                return;
            }
            self.blend = None;
        }
        for (index, transition) in state.transitions.iter().enumerate() {
            if frame.matches(&transition.conditions, pending_press == Some(index)) {
                self.blend = (transition.blend_seconds > 0.0).then_some(Blend {
                    previous: self.current,
                    elapsed: 0.0,
                    duration: transition.blend_seconds,
                    pending_press: None,
                });
                self.current = Playback::new(transition.to);
                break;
            }
        }
    }

    pub(crate) fn pose(&self) -> AnimationMachinePose {
        let current = self.current.pose(&self.states[self.current.state]);
        let previous = self
            .blend
            .as_ref()
            .map(|blend| blend.previous.pose(&self.states[blend.previous.state]));
        AnimationMachinePose {
            current,
            previous,
            weight: self.blend_weight(),
        }
    }

    pub(crate) fn snapshot(&self) -> AnimationMachineSnapshot<'_> {
        let state = &self.states[self.current.state];
        AnimationMachineSnapshot {
            state: &state.name,
            seconds: self.current.pose(state).seconds,
            previous: self
                .blend
                .as_ref()
                .map(|blend| self.states[blend.previous.state].name.as_str()),
            blend: self.blend_weight(),
        }
    }

    fn blend_weight(&self) -> f32 {
        self.blend
            .as_ref()
            .map_or(1.0, |blend| (blend.elapsed / blend.duration) as f32)
    }
}
