use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    mem::discriminant,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_gameplay::{
    GAME_VARIABLE_PREFIX, GameplayValue, valid_gameplay_reference, valid_gameplay_text,
};
use zeph_input::{Action, ActionMap};

use crate::{CharacterTriggerPhase, components::validate_entity_reference_path};

#[cfg(test)]
mod tests;

pub const MAX_BEHAVIOR_STATES: usize = 64;
pub const MAX_BEHAVIOR_TRANSITIONS: usize = 128;
pub const MAX_BEHAVIOR_CONDITIONS: usize = 8;
pub const MAX_BEHAVIOR_ENTRY_WRITES: usize = 16;
pub const MAX_BEHAVIOR_MOTION_OFFSET: f32 = 1000.0;
pub const MAX_BEHAVIOR_MOTION_SPEED: f32 = 1000.0;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BehaviorStateMachine {
    pub initial: String,
    pub states: Vec<BehaviorState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<BehaviorTransition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_variable: Option<String>,
}

impl Default for BehaviorStateMachine {
    fn default() -> Self {
        Self {
            initial: "State 1".into(),
            states: vec![BehaviorState {
                name: "State 1".into(),
                motion: BehaviorMotion::Hold,
                motor_action_on_enter: None,
                on_enter: Vec::new(),
            }],
            transitions: Vec::new(),
            state_variable: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BehaviorState {
    pub name: String,
    #[serde(default, skip_serializing_if = "BehaviorMotion::is_hold")]
    pub motion: BehaviorMotion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motor_action_on_enter: Option<BehaviorMotorAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_enter: Vec<BehaviorWrite>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BehaviorMotorAction {
    Jump,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BehaviorMotion {
    #[default]
    Hold,
    PlayerInput,
    MoveTo {
        offset: [f32; 3],
        speed: f32,
    },
    PingPong {
        offset: [f32; 3],
        speed: f32,
    },
    /// World XY movement intent, scaled by the actor's Top-Down Movement speed.
    #[serde(rename = "motor2d")]
    Motor2d {
        direction: [f32; 2],
    },
    /// World XZ movement intent, scaled by the actor's Character Motor 3D speed.
    #[serde(rename = "motor3d")]
    Motor3d {
        direction: [f32; 2],
    },
}

impl BehaviorMotion {
    pub fn is_hold(&self) -> bool {
        matches!(self, Self::Hold)
    }

    fn validate(self) -> Result<()> {
        match self {
            Self::Hold | Self::PlayerInput => Ok(()),
            Self::MoveTo { offset, speed } | Self::PingPong { offset, speed } => {
                ensure!(
                    offset
                        .iter()
                        .all(|axis| axis.abs() <= MAX_BEHAVIOR_MOTION_OFFSET)
                        && speed > 0.0
                        && speed <= MAX_BEHAVIOR_MOTION_SPEED,
                    "gameplay state motion requires a finite offset and positive speed"
                );
                Ok(())
            }
            Self::Motor2d { direction: [x, y] } | Self::Motor3d { direction: [x, y] } => {
                ensure!(
                    x.hypot(y) <= 1.0 + 1e-6,
                    "gameplay state motor direction must be finite and have length at most 1"
                );
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BehaviorWrite {
    pub variable: String,
    pub value: GameplayValue,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BehaviorTransition {
    pub from: String,
    pub to: String,
    pub when: BehaviorCondition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<BehaviorCondition>,
}

impl BehaviorTransition {
    pub(crate) fn conditions(&self) -> impl Iterator<Item = &BehaviorCondition> {
        std::iter::once(&self.when).chain(&self.also)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BehaviorCondition {
    Trigger {
        entity: String,
        phase: CharacterTriggerPhase,
    },
    AfterTicks {
        ticks: u32,
    },
    Equals {
        variable: String,
        value: GameplayValue,
    },
    CompareInteger {
        variable: String,
        comparison: IntegerComparison,
        value: i32,
    },
    Pressed {
        action: Action,
    },
    PointerOverVisual,
    PointerOutsideVisual,
    WorldFocused,
    WorldUnfocused,
    WorldActivated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegerComparison {
    LessThan,
    AtMost,
    AtLeast,
    GreaterThan,
}

impl BehaviorCondition {
    fn operand(&self) -> Option<(&str, Cow<'_, GameplayValue>)> {
        match self {
            Self::Equals { variable, value } => Some((variable, Cow::Borrowed(value))),
            Self::CompareInteger {
                variable, value, ..
            } => Some((variable, Cow::Owned(GameplayValue::Integer(*value)))),
            _ => None,
        }
    }

    pub(crate) fn variable_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Equals { variable, .. } | Self::CompareInteger { variable, .. } => Some(variable),
            _ => None,
        }
    }
}

impl BehaviorStateMachine {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=MAX_BEHAVIOR_STATES).contains(&self.states.len()),
            "a gameplay state machine requires 1 to {MAX_BEHAVIOR_STATES} states"
        );
        ensure!(
            self.transitions.len() <= MAX_BEHAVIOR_TRANSITIONS,
            "a gameplay state machine supports up to {MAX_BEHAVIOR_TRANSITIONS} transitions"
        );
        let motor_2d = self.uses_motor_2d();
        let motor_3d = self.uses_motor_3d();
        let visual_motion = self.owns_motion();
        ensure!(
            !(motor_2d && motor_3d),
            "a gameplay state machine cannot combine 2D and 3D motor motion"
        );
        ensure!(
            !(motor_2d && visual_motion),
            "a gameplay state machine cannot combine 2D motor motion and visual offsets"
        );
        ensure!(
            !(motor_3d && visual_motion),
            "a gameplay state machine cannot combine 3D motor motion and visual offsets"
        );
        ensure!(
            !(self.uses_player_input() && visual_motion),
            "a gameplay state machine cannot combine player input and visual offsets"
        );
        ensure!(
            !self.uses_motor_action() || (!motor_2d && !visual_motion),
            "gameplay state machine cannot combine 3D motor actions with 2D motor motion or visual offsets"
        );
        if let Some(variable) = &self.state_variable {
            ensure!(
                valid_gameplay_reference(variable.as_bytes()),
                "invalid state variable {variable:?}"
            );
        }
        let mut names = BTreeSet::new();
        for state in &self.states {
            ensure!(
                !state.name.trim().is_empty()
                    && state.name.len() <= 64
                    && !state.name.chars().any(char::is_control),
                "gameplay state name must contain 1 to 64 bytes and no control characters"
            );
            ensure!(
                names.insert(state.name.as_str()),
                "duplicate gameplay state {:?}",
                state.name
            );
            ensure!(
                self.state_variable.is_none() || valid_gameplay_text(state.name.as_bytes()),
                "gameplay state names written to a Text variable must be printable ASCII"
            );
            state.motion.validate()?;
            let mut outputs: BTreeSet<_> = self.state_variable.as_deref().into_iter().collect();
            ensure!(
                state.on_enter.len() <= MAX_BEHAVIOR_ENTRY_WRITES,
                "a gameplay state supports up to {MAX_BEHAVIOR_ENTRY_WRITES} entry writes"
            );
            for write in &state.on_enter {
                validate_operand(&write.variable, &write.value)?;
                ensure!(
                    outputs.insert(write.variable.as_str()),
                    "duplicate state write to {:?}",
                    write.variable
                );
            }
        }
        ensure!(
            names.contains(self.initial.as_str()),
            "initial gameplay state {:?} is missing",
            self.initial
        );
        for transition in &self.transitions {
            ensure!(
                names.contains(transition.from.as_str()) && names.contains(transition.to.as_str()),
                "gameplay transition {:?} to {:?} refers to a missing state",
                transition.from,
                transition.to
            );
            ensure!(
                transition.also.len() < MAX_BEHAVIOR_CONDITIONS,
                "a gameplay transition supports up to {MAX_BEHAVIOR_CONDITIONS} conditions"
            );
            let mut pointer = None;
            let mut world_focus = None;
            for condition in transition.conditions() {
                match condition {
                    BehaviorCondition::Trigger { entity, .. } => {
                        validate_entity_reference_path(entity)?
                    }
                    BehaviorCondition::AfterTicks { ticks } => {
                        ensure!(*ticks > 0, "elapsed tick count must be positive")
                    }
                    BehaviorCondition::Equals { variable, value } => {
                        validate_operand(variable, value)?
                    }
                    BehaviorCondition::CompareInteger {
                        variable, value, ..
                    } => validate_operand(variable, &GameplayValue::Integer(*value))?,
                    BehaviorCondition::Pressed { .. } => {}
                    BehaviorCondition::PointerOverVisual
                    | BehaviorCondition::PointerOutsideVisual => {
                        let over = matches!(condition, BehaviorCondition::PointerOverVisual);
                        ensure!(
                            pointer.is_none_or(|previous| previous == over),
                            "a gameplay transition cannot require the pointer both over and outside its visual"
                        );
                        pointer = Some(over);
                    }
                    BehaviorCondition::WorldFocused
                    | BehaviorCondition::WorldUnfocused
                    | BehaviorCondition::WorldActivated => {
                        let focused = !matches!(condition, BehaviorCondition::WorldUnfocused);
                        ensure!(
                            world_focus.is_none_or(|previous| previous == focused),
                            "a gameplay transition cannot require world focus and lack of focus"
                        );
                        world_focus = Some(focused);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn validate_values(&self, declarations: &BTreeMap<String, GameplayValue>) -> Result<()> {
        self.validate_value_types(|name| Some(declarations.get(name)))
    }

    pub(crate) fn validate_game_defaults(
        &self,
        defaults: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        self.validate_value_types(|name| {
            name.strip_prefix(GAME_VARIABLE_PREFIX)
                .map(|key| defaults.get(key))
        })
    }

    fn validate_value_types<'a>(
        &self,
        declaration: impl Fn(&str) -> Option<Option<&'a GameplayValue>>,
    ) -> Result<()> {
        if let Some(name) = self.state_variable.as_deref()
            && let Some(declared) = declaration(name)
        {
            ensure!(
                matches!(declared, Some(GameplayValue::Text(_))),
                "gameplay state output {name:?} requires a declared Text variable"
            );
        }
        for (name, value) in self.operands() {
            if let Some(declared) = declaration(name) {
                let declared =
                    declared.with_context(|| format!("unknown gameplay variable {name:?}"))?;
                ensure!(
                    discriminant(value.as_ref()) == discriminant(declared),
                    "gameplay state operand for {name:?} must be {}",
                    declared.type_label()
                );
            }
        }
        Ok(())
    }

    pub fn validate_actions(&self, map: &ActionMap) -> Result<()> {
        for condition in self
            .transitions
            .iter()
            .flat_map(BehaviorTransition::conditions)
        {
            if let BehaviorCondition::Pressed {
                action: Action::Named(name),
            } = condition
            {
                ensure!(
                    map.named_actions.contains(name),
                    "gameplay transition references undeclared action {name:?}"
                );
            }
        }
        Ok(())
    }

    pub fn uses_visual_pointer(&self) -> bool {
        self.transitions
            .iter()
            .flat_map(BehaviorTransition::conditions)
            .any(|condition| {
                matches!(
                    condition,
                    BehaviorCondition::PointerOverVisual | BehaviorCondition::PointerOutsideVisual
                )
            })
    }

    pub(crate) fn uses_world_selection(&self) -> bool {
        self.transitions
            .iter()
            .flat_map(BehaviorTransition::conditions)
            .any(|condition| {
                matches!(
                    condition,
                    BehaviorCondition::WorldFocused
                        | BehaviorCondition::WorldUnfocused
                        | BehaviorCondition::WorldActivated
                )
            })
    }

    pub(crate) fn reads_or_writes(&self, name: &str) -> bool {
        self.state_variable.as_deref() == Some(name)
            || self.operands().any(|(variable, _)| variable == name)
    }

    pub(crate) fn operands(&self) -> impl Iterator<Item = (&str, Cow<'_, GameplayValue>)> {
        self.transitions
            .iter()
            .flat_map(BehaviorTransition::conditions)
            .filter_map(BehaviorCondition::operand)
            .chain(
                self.states
                    .iter()
                    .flat_map(|state| &state.on_enter)
                    .map(|write| (write.variable.as_str(), Cow::Borrowed(&write.value))),
            )
    }

    pub(crate) fn trigger_references(&self) -> impl Iterator<Item = (&str, CharacterTriggerPhase)> {
        self.transitions
            .iter()
            .flat_map(BehaviorTransition::conditions)
            .filter_map(|condition| match condition {
                BehaviorCondition::Trigger { entity, phase } => Some((entity.as_str(), *phase)),
                _ => None,
            })
    }

    pub(crate) fn remap_triggers(&mut self, remap: impl Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        for transition in &mut self.transitions {
            for condition in std::iter::once(&mut transition.when).chain(&mut transition.also) {
                if let BehaviorCondition::Trigger { entity, .. } = condition
                    && let Some(target) = remap(entity).filter(|target| target != entity)
                {
                    *entity = target;
                    changed = true;
                }
            }
        }
        changed
    }

    pub(crate) fn owns_motion(&self) -> bool {
        self.states.iter().any(|state| {
            matches!(
                state.motion,
                BehaviorMotion::MoveTo { .. } | BehaviorMotion::PingPong { .. }
            )
        })
    }

    pub fn uses_motor_2d(&self) -> bool {
        self.states
            .iter()
            .any(|state| matches!(state.motion, BehaviorMotion::Motor2d { .. }))
    }

    pub fn uses_motor_3d(&self) -> bool {
        self.states
            .iter()
            .any(|state| matches!(state.motion, BehaviorMotion::Motor3d { .. }))
    }

    pub fn uses_motor_action(&self) -> bool {
        self.states
            .iter()
            .any(|state| state.motor_action_on_enter.is_some())
    }

    pub fn uses_player_input(&self) -> bool {
        self.states
            .iter()
            .any(|state| state.motion == BehaviorMotion::PlayerInput)
    }
}

fn validate_operand(name: &str, value: &GameplayValue) -> Result<()> {
    ensure!(
        valid_gameplay_reference(name.as_bytes()) && value.is_valid(),
        "invalid gameplay state operand for {name:?}"
    );
    Ok(())
}
