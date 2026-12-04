use serde::{Deserialize, Serialize};
use zeph_gameplay::{GameplayValue, properties::EntityAnimationProperties};
use zeph_input::Action;

use super::AnimationCondition;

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
