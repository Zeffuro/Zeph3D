use std::{collections::BTreeMap, mem::discriminant, sync::Arc};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_gameplay::{
    GameplayValue,
    properties::{
        ANIMATION_STATE_FIELD, AnimationInputValue, EntityAnimationProperties, MAX_ANIMATION_INPUTS,
    },
    valid_gameplay_name, valid_gameplay_reference,
};
use zeph_input::{Action, ActionMap};

mod conditions;
#[cfg(test)]
mod tests;

use conditions::ConditionFrame;
pub use conditions::{
    AnimationControllerSample, AnimationControllerSpeed, AnimationDirection,
    AnimationSpeedComparison,
};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationStateMachine {
    pub initial: String,
    pub states: Vec<AnimationState>,
    #[serde(
        default,
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub inputs: BTreeMap<String, AnimationInputValue>,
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
    InputEquals {
        input: String,
        value: AnimationInputValue,
    },
    ControllerGrounded {
        grounded: bool,
    },
    ControllerAirborneOutsideStep,
    ControllerDirection {
        direction: AnimationDirection,
    },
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

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn validate_spawned(&self) -> Result<()> {
        ensure!(
            !self
                .transitions
                .iter()
                .flat_map(AnimationTransition::conditions)
                .any(|condition| {
                    matches!(
                        condition,
                        AnimationCondition::ControllerGrounded { .. }
                            | AnimationCondition::ControllerAirborneOutsideStep
                            | AnimationCondition::ControllerDirection { .. }
                            | AnimationCondition::ControllerSpeed { .. }
                    )
                }),
            "spawned animation graphs need transitions independent of a character controller"
        );
        Ok(())
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn uses_spawned_action_input(&self) -> bool {
        self.transitions
            .iter()
            .flat_map(AnimationTransition::conditions)
            .any(|condition| matches!(condition, AnimationCondition::Pressed { .. }))
    }

    fn validated_indices(&self) -> Result<BTreeMap<&str, usize>> {
        ensure!(
            self.inputs.len() <= MAX_ANIMATION_INPUTS,
            "an animation graph can declare up to {MAX_ANIMATION_INPUTS} script inputs"
        );
        for (input, value) in &self.inputs {
            ensure!(
                valid_gameplay_name(input.as_bytes()) && input != ANIMATION_STATE_FIELD,
                "invalid animation input ID {input:?}"
            );
            ensure!(
                value.is_valid(),
                "invalid default for animation input {input:?}"
            );
        }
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
                    | AnimationCondition::ControllerDirection { .. }
                    | AnimationCondition::ControllerAirborneOutsideStep => {}
                    AnimationCondition::Equals { variable, value } => ensure!(
                        valid_gameplay_reference(variable.as_bytes()) && value.is_valid(),
                        "animation transition has an invalid gameplay operand for {variable:?}"
                    ),
                    AnimationCondition::InputEquals { input, value } => {
                        let initial = self.inputs.get(input).with_context(|| {
                            format!("transition references undeclared animation input {input:?}")
                        })?;
                        ensure!(
                            discriminant(initial) == discriminant(value) && value.is_valid(),
                            "animation input {input:?} requires a valid {} operand",
                            initial.type_label()
                        );
                    }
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
    #[serde(skip)]
    pub clip_progress: f32,
    #[serde(skip)]
    pub controller: Option<AnimationControllerSample>,
    pub previous: Option<&'a str>,
    pub blend: f32,
}

struct State {
    name: Arc<str>,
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
    directional: bool,
    blend_seconds: f64,
}

#[derive(Clone, Copy)]
struct Playback {
    state: usize,
    seconds: f64,
    directional: bool,
}

impl Playback {
    fn new(state: usize) -> Self {
        Self {
            state,
            seconds: 0.0,
            directional: false,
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
    states: Arc<[State]>,
    initial_properties: Option<Arc<EntityAnimationProperties>>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    initial: usize,
    current: Playback,
    blend: Option<Blend>,
    last_controller: Option<AnimationControllerSample>,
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
                name: Arc::from(state.name.as_str()),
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
                    directional: transition.conditions().any(|condition| {
                        matches!(condition, AnimationCondition::ControllerDirection { .. })
                    }),
                    blend_seconds: f64::from(transition.blend_seconds),
                });
        }
        let initial = indices[machine.initial.as_str()];
        let initial_properties =
            EntityAnimationProperties::new(Arc::clone(&states[initial].name), &machine.inputs);
        Ok(Self {
            states: states.into(),
            initial_properties: Some(Arc::new(initial_properties)),
            #[cfg(any(feature = "luau", feature = "wasm"))]
            initial,
            current: Playback::new(initial),
            blend: None,
            last_controller: None,
        })
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn fresh(&self) -> Self {
        Self {
            states: Arc::clone(&self.states),
            initial_properties: self.initial_properties.clone(),
            initial: self.initial,
            current: Playback::new(self.initial),
            blend: None,
            last_controller: None,
        }
    }

    pub(crate) fn without_script_properties(mut self) -> Self {
        self.initial_properties = None;
        self
    }

    pub(crate) fn initial_properties(&self) -> Option<&EntityAnimationProperties> {
        self.initial_properties.as_deref()
    }

    pub(crate) fn state_name(&self) -> &Arc<str> {
        &self.states[self.current.state].name
    }

    pub(crate) fn state_index(&self) -> usize {
        self.current.state
    }

    #[cfg(test)]
    fn step<'v>(
        &mut self,
        dt: f32,
        pressed: impl Fn(Action) -> bool,
        value: impl Fn(&str) -> Option<&'v GameplayValue>,
        controller: Option<AnimationControllerSample>,
    ) {
        self.step_with_properties(dt, pressed, value, controller, None);
    }

    pub(crate) fn step_with_properties<'v>(
        &mut self,
        dt: f32,
        pressed: impl Fn(Action) -> bool,
        value: impl Fn(&str) -> Option<&'v GameplayValue>,
        controller: Option<AnimationControllerSample>,
        properties: Option<&EntityAnimationProperties>,
    ) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.last_controller = controller;
        let dt = f64::from(dt);
        let state = &self.states[self.current.state];
        self.current.advance(state, dt);
        let frame = ConditionFrame {
            pressed,
            value,
            animation: properties.or(self.initial_properties.as_deref()),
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
                let next = &self.states[transition.to];
                let mut playback = Playback::new(transition.to);
                playback.directional = next.looping && transition.directional;
                // Keep the stride phase across pivots, but start a new gait after idle or a jump.
                if self.current.directional && playback.directional {
                    playback.seconds =
                        self.current.seconds / f64::from(state.duration) * f64::from(next.duration);
                }
                self.current = playback;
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
        let seconds = self.current.pose(state).seconds;
        AnimationMachineSnapshot {
            state: &state.name,
            seconds,
            clip_progress: seconds / state.duration,
            controller: self.last_controller,
            previous: self
                .blend
                .as_ref()
                .map(|blend| self.states[blend.previous.state].name.as_ref()),
            blend: self.blend_weight(),
        }
    }

    fn blend_weight(&self) -> f32 {
        self.blend
            .as_ref()
            .map_or(1.0, |blend| (blend.elapsed / blend.duration) as f32)
    }
}
