use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use zeph_gameplay::{GameplayValue, properties::EntityAnimationProperties};
use zeph_input::Action;

use super::AnimationCondition;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationDirection {
    Forward,
    ForwardRight,
    Right,
    BackwardRight,
    Backward,
    BackwardLeft,
    Left,
    ForwardLeft,
}

impl AnimationDirection {
    pub const ALL: [Self; 8] = [
        Self::Forward,
        Self::ForwardRight,
        Self::Right,
        Self::BackwardRight,
        Self::Backward,
        Self::BackwardLeft,
        Self::Left,
        Self::ForwardLeft,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Forward => "Forward",
            Self::ForwardRight => "Forward right",
            Self::Right => "Right",
            Self::BackwardRight => "Backward right",
            Self::Backward => "Backward",
            Self::BackwardLeft => "Backward left",
            Self::Left => "Left",
            Self::ForwardLeft => "Forward left",
        }
    }

    pub(crate) fn from_motion(delta: Vec2, heading: Vec3) -> Option<Self> {
        let forward = Vec2::new(heading.x, heading.z);
        let along = forward.dot(delta);
        let right = forward.perp_dot(delta);
        if !along.is_finite() || !right.is_finite() || (along == 0.0 && right == 0.0) {
            return None;
        }
        let diagonal = std::f32::consts::SQRT_2 - 1.0;
        Some(if right.abs() <= along.abs() * diagonal {
            if along > 0.0 {
                Self::Forward
            } else {
                Self::Backward
            }
        } else if along.abs() <= right.abs() * diagonal {
            if right > 0.0 { Self::Right } else { Self::Left }
        } else {
            match (along > 0.0, right > 0.0) {
                (true, true) => Self::ForwardRight,
                (true, false) => Self::ForwardLeft,
                (false, true) => Self::BackwardRight,
                (false, false) => Self::BackwardLeft,
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationControllerSpeed {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationSpeedComparison {
    Above,
    AtOrBelow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnimationControllerSample {
    Spatial {
        grounded: bool,
        auto_stepping: bool,
        direction: Option<AnimationDirection>,
        horizontal_speed: f32,
        vertical_speed: f32,
    },
    Planar {
        speed: f32,
    },
}

impl AnimationControllerSample {
    fn speed(self, axis: AnimationControllerSpeed) -> Option<f32> {
        match (self, axis) {
            (
                Self::Spatial {
                    horizontal_speed, ..
                },
                AnimationControllerSpeed::Horizontal,
            ) => Some(horizontal_speed),
            (Self::Spatial { vertical_speed, .. }, AnimationControllerSpeed::Vertical) => {
                Some(vertical_speed)
            }
            (Self::Planar { speed }, AnimationControllerSpeed::Horizontal) => Some(speed),
            (Self::Planar { .. }, AnimationControllerSpeed::Vertical) => None,
        }
    }
}

pub(super) struct ConditionFrame<'a, P, V> {
    pub(super) pressed: P,
    pub(super) value: V,
    pub(super) animation: Option<&'a EntityAnimationProperties>,
    pub(super) controller: Option<AnimationControllerSample>,
    pub(super) finished: bool,
}

impl<'v, P, V> ConditionFrame<'_, P, V>
where
    P: Fn(Action) -> bool,
    V: Fn(&str) -> Option<&'v GameplayValue>,
{
    pub(super) fn matches(&self, conditions: &[AnimationCondition], queued: bool) -> bool {
        conditions.iter().all(|condition| match condition {
            AnimationCondition::Pressed { action } => queued || (self.pressed)(*action),
            AnimationCondition::Equals { variable, value } => (self.value)(variable) == Some(value),
            AnimationCondition::InputEquals { input, value } => {
                self.animation.and_then(|instance| instance.input(input)) == Some(*value)
            }
            AnimationCondition::ControllerGrounded { grounded } => matches!(
                self.controller, Some(AnimationControllerSample::Spatial { grounded: value, .. }) if value == *grounded
            ),
            AnimationCondition::ControllerAirborneOutsideStep => matches!(
                self.controller, Some(AnimationControllerSample::Spatial { grounded: false, auto_stepping: false, .. })
            ),
            AnimationCondition::ControllerDirection { direction } => matches!(
                self.controller, Some(AnimationControllerSample::Spatial { direction: Some(value), .. }) if value == *direction
            ),
            AnimationCondition::ControllerSpeed {
                speed,
                comparison,
                meters_per_second,
            } => self.controller.and_then(|sample| sample.speed(*speed)).is_some_and(|actual| {
                match comparison {
                    AnimationSpeedComparison::Above => actual > *meters_per_second,
                    AnimationSpeedComparison::AtOrBelow => actual <= *meters_per_second,
                }
            }),
            AnimationCondition::Finished => self.finished,
        })
    }
}
