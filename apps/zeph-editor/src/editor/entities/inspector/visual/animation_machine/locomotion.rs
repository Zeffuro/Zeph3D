use zeph_render::{
    AnimationCondition, AnimationControllerSpeed, AnimationSpeedComparison, AnimationState,
    AnimationStateMachine, AnimationTransition, LocomotionSettings,
};

const IDLE: &str = "Idle";
const WALK: &str = "Walk";
const RISE: &str = "Rise";
const FALL: &str = "Fall";

pub(super) fn editable_graph(
    locomotion: &LocomotionSettings,
    jump_enabled: bool,
) -> AnimationStateMachine {
    let rise = locomotion.jump.as_deref().filter(|_| jump_enabled);
    let fall = locomotion.fall.as_deref();
    let states = [
        (IDLE, Some(locomotion.idle.as_str()), true),
        (WALK, Some(locomotion.walk.as_str()), true),
        (RISE, rise, false),
        (FALL, fall, true),
    ]
    .into_iter()
    .filter_map(|(name, clip, looping)| {
        Some(AnimationState {
            name: name.into(),
            clip: clip?.into(),
            looping,
            playback_speed: 1.0,
        })
    })
    .collect::<Vec<_>>();

    use AnimationControllerSpeed::{Horizontal, Vertical};
    use AnimationSpeedComparison::{Above, AtOrBelow};
    let speed = |speed, comparison, meters_per_second| AnimationCondition::ControllerSpeed {
        speed,
        comparison,
        meters_per_second,
    };
    let grounded = |grounded| AnimationCondition::ControllerGrounded { grounded };
    let airborne = |comparison| match comparison {
        Above => grounded(false),
        AtOrBelow => AnimationCondition::ControllerAirborneOutsideStep,
    };
    let mut transitions = Vec::new();
    for state in &states {
        let mut add = |to: &str, when, also| {
            if state.name != to {
                transitions.push(AnimationTransition {
                    from: state.name.clone(),
                    to: to.into(),
                    when,
                    also,
                    blend_seconds: 0.12,
                });
            }
        };
        for (to, clip, comparison) in [(RISE, rise, Above), (FALL, fall, AtOrBelow)] {
            if clip.is_some() {
                add(
                    to,
                    airborne(comparison),
                    vec![speed(Vertical, comparison, 0.0)],
                );
            }
        }
        for (to, comparison) in [(IDLE, AtOrBelow), (WALK, Above)] {
            add(
                to,
                speed(Horizontal, comparison, 0.04),
                vec![grounded(true)],
            );
        }
        if rise.is_none() && fall.is_none() {
            add(
                IDLE,
                AnimationCondition::ControllerAirborneOutsideStep,
                Vec::new(),
            );
        } else {
            for (clip, comparison) in [(rise, Above), (fall, AtOrBelow)] {
                if clip.is_none() {
                    add(
                        IDLE,
                        airborne(comparison),
                        vec![speed(Vertical, comparison, 0.0)],
                    );
                }
            }
        }
    }
    AnimationStateMachine {
        inputs: Default::default(),
        initial: IDLE.into(),
        states,
        transitions,
    }
}
