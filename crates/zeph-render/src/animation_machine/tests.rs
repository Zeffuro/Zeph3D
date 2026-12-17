use zeph_input::ActionName;

use super::*;

fn signal() -> Action {
    Action::Named(ActionName::new("transmit_signal").unwrap())
}

fn state(name: &str, clip: &str, looping: bool) -> AnimationState {
    AnimationState {
        name: name.into(),
        clip: clip.into(),
        looping,
        playback_speed: 1.0,
    }
}

fn transition(
    from: &str,
    to: &str,
    when: AnimationCondition,
    blend_seconds: f32,
) -> AnimationTransition {
    AnimationTransition {
        from: from.into(),
        to: to.into(),
        when,
        also: Vec::new(),
        blend_seconds,
    }
}

fn machine() -> AnimationStateMachine {
    AnimationStateMachine {
        initial: "Latch glows".into(),
        inputs: BTreeMap::new(),
        states: vec![
            state("Latch glows", "Slow Pulses", true),
            state("Ouvrir", "Turn Key", false),
            state("Open", "Steady Glow", true),
        ],
        transitions: vec![
            transition(
                "Latch glows",
                "Ouvrir",
                AnimationCondition::Pressed { action: signal() },
                0.0,
            ),
            transition("Ouvrir", "Open", AnimationCondition::Finished, 0.0),
        ],
    }
}

fn resolve(clip: &str) -> Option<(usize, f32)> {
    match clip {
        "Slow Pulses" => Some((7, 0.5)),
        "Turn Key" => Some((3, 1.0)),
        "Steady Glow" => Some((4, 0.5)),
        _ => None,
    }
}

fn advance(animator: &mut Animator, dt: f32, actions: &[Action]) {
    animator.step(dt, |action| actions.contains(&action), |_| None, None);
}

#[test]
fn animation_input_conditions_require_declared_matching_finite_operands() {
    let mut machine = machine();
    machine.transitions[0].when = AnimationCondition::InputEquals {
        input: "power".into(),
        value: AnimationInputValue::Toggle(true),
    };
    assert!(machine.validate().is_err());
    machine
        .inputs
        .insert("power".into(), AnimationInputValue::Number(0.25));
    assert!(machine.validate().is_err());
    machine.transitions[0].when = AnimationCondition::InputEquals {
        input: "power".into(),
        value: AnimationInputValue::Number(f32::INFINITY),
    };
    assert!(machine.validate().is_err());
    machine.transitions[0].when = AnimationCondition::InputEquals {
        input: "power".into(),
        value: AnimationInputValue::Number(0.25),
    };
    machine.inputs.insert(
        ANIMATION_STATE_FIELD.into(),
        AnimationInputValue::Toggle(true),
    );
    assert!(machine.validate().is_err());
    machine.inputs.remove(ANIMATION_STATE_FIELD);

    let serialized = serde_json::to_string(&machine).unwrap();
    let reloaded: AnimationStateMachine = serde_json::from_str(&serialized).unwrap();
    assert_eq!(reloaded, machine);
    let mut animator = Animator::new(&machine, resolve).unwrap();
    advance(&mut animator, 0.125, &[]);
    assert_eq!(animator.snapshot().state, "Ouvrir");
}

#[test]
fn animation_machine_instances_use_independent_relative_clocks() {
    let machine = machine();
    let mut first = Animator::new(&machine, resolve).unwrap();
    let mut second = Animator::new(&machine, resolve).unwrap();

    advance(&mut first, 0.125, &[signal()]);
    advance(&mut second, 0.125, &[]);
    assert_eq!(first.snapshot().state, "Ouvrir");
    assert_eq!(first.snapshot().seconds, 0.0);
    assert_eq!(second.snapshot().state, "Latch glows");
    assert_eq!(second.snapshot().seconds, 0.125);

    advance(&mut first, 0.5, &[]);
    advance(&mut second, 0.5, &[]);
    assert_eq!(second.snapshot().seconds, 0.125);
    advance(&mut second, 0.125, &[signal()]);
    assert_eq!(first.snapshot().seconds, 0.5);
    assert_eq!(second.snapshot().seconds, 0.0);
}

#[test]
fn animation_machine_speed_scales_clips_and_keeps_blend_in_world_time() {
    let mut machine = machine();
    machine.states[0].playback_speed = 0.5;
    machine.states[1].playback_speed = 2.0;
    machine.transitions[0].blend_seconds = 0.25;
    let mut animator = Animator::new(&machine, resolve).unwrap();

    advance(&mut animator, 0.125, &[signal()]);
    advance(&mut animator, 0.125, &[]);
    let blend = animator.pose();
    assert_eq!(blend.previous.unwrap().seconds, 0.125);
    assert_eq!(blend.current.seconds, 0.25);
    assert_eq!(blend.weight, 0.5);

    advance(&mut animator, 0.125, &[]);
    assert_eq!(animator.pose().weight, 1.0);
    assert_eq!(animator.snapshot().seconds, 0.5);
    advance(&mut animator, 0.125, &[]);
    assert_eq!(animator.snapshot().state, "Ouvrir");
    advance(&mut animator, 0.125, &[]);
    assert_eq!(animator.snapshot().state, "Open");

    let mut slow_loop = Animator::new(&machine, resolve).unwrap();
    advance(&mut slow_loop, 1.25, &[]);
    assert_eq!(slow_loop.snapshot().seconds, 0.125);
}

#[test]
fn animation_machine_speed_defaults_for_existing_states_and_validates_edits() {
    let prior = serde_json::json!({"initial": "Watch", "states": [
        {"name": "Watch", "clip": "Slow Pulses", "looping": true},
    ]});
    let mut machine: AnimationStateMachine = serde_json::from_value(prior.clone()).unwrap();
    assert_eq!(machine.states[0].playback_speed, 1.0);
    assert_eq!(serde_json::to_value(&machine).unwrap(), prior);

    machine.states[0].playback_speed = 0.75;
    let edited = serde_json::to_value(&machine).unwrap();
    assert_eq!(edited["states"][0]["playback_speed"], 0.75);
    assert_eq!(
        serde_json::from_value::<AnimationStateMachine>(edited).unwrap(),
        machine
    );

    for speed in [0.0, -0.5, f32::INFINITY, f32::NAN] {
        machine.states[0].playback_speed = speed;
        assert!(
            machine
                .validate()
                .unwrap_err()
                .to_string()
                .contains("playback speed")
        );
    }
}

#[test]
fn animation_machine_speed_keeps_the_loop_phase_after_large_advances() {
    let mut machine = machine();
    let speed = 1e30_f32;
    let dt = 1.0 / 60.0;
    let duration = 0.6_f32;
    machine.states[0].playback_speed = speed;
    let mut animator = Animator::new(&machine, |clip| {
        resolve(clip).map(|(index, seconds)| (index, if index == 7 { duration } else { seconds }))
    })
    .unwrap();

    let duration = f64::from(duration);
    let progress = (f64::from(speed) * f64::from(dt)).rem_euclid(duration);
    advance(&mut animator, dt, &[]);
    assert_eq!(animator.snapshot().seconds, progress as f32);
    advance(&mut animator, dt, &[]);
    assert_eq!(
        animator.snapshot().seconds,
        (progress * 2.0).rem_euclid(duration) as f32
    );
    assert_ne!(animator.snapshot().seconds, progress as f32);
}

#[test]
fn animation_machine_finishes_a_one_shot_on_the_fixed_tick_boundary() {
    let mut animator = Animator::new(&machine(), resolve).unwrap();
    let dt = 1.0 / 60.0;
    advance(&mut animator, dt, &[signal()]);
    for _ in 0..59 {
        advance(&mut animator, dt, &[]);
    }
    let pose = animator.pose();
    assert_eq!(pose.current.clip, 3);
    assert!(!pose.current.looping);
    assert!(pose.current.seconds < 1.0);
    advance(&mut animator, dt, &[]);
    assert_eq!(animator.snapshot().state, "Open");
    assert_eq!(animator.snapshot().seconds, 0.0);
}

#[test]
fn animation_machine_uses_authored_priority_for_typed_and_pressed_conditions() {
    let mut machine = machine();
    let expected = GameplayValue::Toggle(true);
    machine.transitions.insert(
        0,
        transition(
            "Latch glows",
            "Open",
            AnimationCondition::Equals {
                variable: "game/latch_ready".into(),
                value: expected.clone(),
            },
            0.0,
        ),
    );
    let values = BTreeMap::from([("game/latch_ready".into(), expected)]);
    machine.validate_values(&values).unwrap();
    let mut equals_first = Animator::new(&machine, resolve).unwrap();
    machine.transitions.swap(0, 1);
    let mut pressed_first = Animator::new(&machine, resolve).unwrap();
    for animator in [&mut equals_first, &mut pressed_first] {
        animator.step(
            0.125,
            |action| action == signal(),
            |name| values.get(name),
            None,
        );
    }
    assert_eq!(equals_first.snapshot().state, "Open");
    assert_eq!(pressed_first.snapshot().state, "Ouvrir");
}

#[test]
fn animation_direction_tracks_eight_sectors_relative_to_heading() {
    use AnimationDirection::*;
    use glam::{Vec2, Vec3};

    let classify = AnimationDirection::from_motion;
    assert_eq!(classify(Vec2::ZERO, Vec3::NEG_Z), None);
    assert_eq!(classify(Vec2::Y, Vec3::Y), None);
    assert_eq!(classify(Vec2::NAN, Vec3::NEG_Z), None);
    for (delta, expected) in [
        (Vec2::NEG_Y, Forward),
        (Vec2::new(0.41, -1.0), Forward),
        (Vec2::new(0.42, -1.0), ForwardRight),
        (Vec2::X, Right),
        (Vec2::new(1.0, 0.42), BackwardRight),
        (Vec2::Y, Backward),
        (Vec2::new(-1.0, 1.0), BackwardLeft),
        (Vec2::new(-1.0, 0.41), Left),
        (Vec2::new(-1.0, -1.0), ForwardLeft),
    ] {
        assert_eq!(classify(delta, Vec3::NEG_Z), Some(expected));
        assert_eq!(classify(delta.perp(), Vec3::X), Some(expected));
    }
}

#[test]
fn animation_direction_matches_only_spatial_motion_and_keeps_loop_phase_on_pivots() {
    use AnimationDirection::{Left, Right};

    let mut machine = machine();
    machine.states[1].looping = true;
    let moving = |direction| AnimationCondition::ControllerDirection { direction };
    machine.transitions = vec![
        transition("Latch glows", "Ouvrir", moving(Right), 0.0),
        transition("Ouvrir", "Open", moving(Left), 0.125),
    ];
    let document = serde_json::to_string(&machine).unwrap();
    let machine: AnimationStateMachine = serde_json::from_str(&document).unwrap();
    #[cfg(any(feature = "luau", feature = "wasm"))]
    assert!(machine.validate_spawned().is_err());
    let mut animator = Animator::new(&machine, resolve).unwrap();
    let spatial = |direction| {
        Some(AnimationControllerSample::Spatial {
            grounded: true,
            auto_stepping: false,
            direction,
            horizontal_speed: 2.0,
            vertical_speed: 0.0,
        })
    };
    for sample in [
        None,
        Some(AnimationControllerSample::Planar { speed: 2.0 }),
        spatial(None),
        spatial(Some(Left)),
    ] {
        animator.step(0.125, |_| false, |_| None, sample);
        assert_eq!(animator.snapshot().state, "Latch glows");
    }
    animator.step(0.125, |_| false, |_| None, spatial(Some(Right)));
    assert_eq!(animator.snapshot().state, "Ouvrir");
    assert_eq!(animator.snapshot().seconds, 0.0);
    animator.step(0.375, |_| false, |_| None, spatial(Some(Left)));
    assert_eq!(animator.snapshot().state, "Open");
    let pose = animator.pose();
    assert_eq!(pose.previous.unwrap().seconds, 0.375);
    assert_eq!(pose.current.seconds, 0.1875);
    assert_eq!(animator.snapshot().clip_progress, 0.375);
}

#[test]
fn animation_machine_matches_all_controller_conditions_on_the_same_tick() {
    let mut machine = machine();
    let transition = &mut machine.transitions[0];
    transition.when = AnimationCondition::ControllerGrounded { grounded: false };
    transition.also = vec![
        AnimationCondition::ControllerSpeed {
            speed: AnimationControllerSpeed::Vertical,
            comparison: AnimationSpeedComparison::AtOrBelow,
            meters_per_second: -0.5,
        },
        AnimationCondition::ControllerSpeed {
            speed: AnimationControllerSpeed::Horizontal,
            comparison: AnimationSpeedComparison::Above,
            meters_per_second: 1.0,
        },
    ];
    let mut animator = Animator::new(&machine, resolve).unwrap();
    let sample = |grounded, horizontal_speed| AnimationControllerSample::Spatial {
        grounded,
        auto_stepping: false,
        direction: None,
        horizontal_speed,
        vertical_speed: -0.5,
    };
    assert_eq!(animator.snapshot().controller, None);
    advance(&mut animator, 0.125, &[]);
    let planar = Some(AnimationControllerSample::Planar { speed: 2.0 });
    animator.step(0.125, |_| false, |_| None, planar);
    assert_eq!(animator.snapshot().controller, planar);
    animator.step(0.0, |_| false, |_| None, Some(sample(false, 3.0)));
    assert_eq!(animator.snapshot().controller, planar);
    animator.step(0.125, |_| false, |_| None, Some(sample(false, 1.0)));
    animator.step(0.125, |_| false, |_| None, Some(sample(true, 2.0)));
    assert_eq!(animator.snapshot().state, "Latch glows");
    let spatial = Some(AnimationControllerSample::Spatial {
        grounded: false,
        auto_stepping: true,
        direction: None,
        horizontal_speed: 2.0,
        vertical_speed: -0.5,
    });
    animator.step(0.125, |_| false, |_| None, spatial);
    assert_eq!(animator.snapshot().state, "Ouvrir");
    assert_eq!(animator.snapshot().controller, spatial);
}

#[test]
fn animation_machine_can_distinguish_unsupported_steps_from_falls() {
    let mut machine = machine();
    machine.transitions[0].when = AnimationCondition::ControllerAirborneOutsideStep;
    let document = serde_json::to_string(&machine).unwrap();
    let machine = serde_json::from_str(&document).unwrap();
    let mut animator = Animator::new(&machine, resolve).unwrap();
    let sample = |grounded, auto_stepping| AnimationControllerSample::Spatial {
        grounded,
        auto_stepping,
        direction: None,
        horizontal_speed: 2.0,
        vertical_speed: -0.5,
    };
    for controller in [
        None,
        Some(AnimationControllerSample::Planar { speed: 2.0 }),
        Some(sample(true, false)),
        Some(sample(false, true)),
    ] {
        animator.step(0.125, |_| false, |_| None, controller);
        assert_eq!(animator.snapshot().state, "Latch glows");
    }
    animator.step(0.125, |_| false, |_| None, Some(sample(false, false)));
    assert_eq!(animator.snapshot().state, "Ouvrir");
}

#[test]
fn animation_machine_drops_a_queued_press_when_its_guard_stops_matching() {
    let mut machine = machine();
    machine.transitions[0].blend_seconds = 0.5;
    machine.transitions[1].when = AnimationCondition::ControllerGrounded { grounded: true };
    machine.transitions[1].also = vec![AnimationCondition::Pressed { action: signal() }];
    let mut animator = Animator::new(&machine, resolve).unwrap();
    let motion = |grounded| AnimationControllerSample::Spatial {
        grounded,
        auto_stepping: false,
        direction: None,
        horizontal_speed: 0.0,
        vertical_speed: 0.0,
    };
    advance(&mut animator, 0.125, &[signal()]);
    animator.step(
        0.125,
        |action| action == signal(),
        |_| None,
        Some(motion(true)),
    );
    animator.step(0.125, |_| false, |_| None, Some(motion(false)));
    animator.step(0.25, |_| false, |_| None, Some(motion(true)));
    assert_eq!(animator.snapshot().state, "Ouvrir");
    animator.step(
        0.125,
        |action| action == signal(),
        |_| None,
        Some(motion(true)),
    );
    assert_eq!(animator.snapshot().state, "Open");
}

#[test]
fn animation_machine_crossfades_independent_phases_and_clamps_its_one_shot() {
    let mut machine = machine();
    machine.transitions[0].blend_seconds = 1.25;
    let mut animator = Animator::new(&machine, resolve).unwrap();

    advance(&mut animator, 0.25, &[signal()]);
    let pose = animator.pose();
    assert_eq!(pose.previous.unwrap().clip, 7);
    assert!(pose.previous.unwrap().looping);
    assert_eq!(pose.previous.unwrap().seconds, 0.25);
    assert_eq!(pose.current.seconds, 0.0);
    assert_eq!(pose.weight, 0.0);

    advance(&mut animator, 0.5, &[]);
    let pose = animator.pose();
    assert_eq!(pose.previous.unwrap().seconds, 0.25);
    assert_eq!(pose.current.seconds, 0.5);
    assert_eq!(pose.weight, 0.4);
    assert_eq!(animator.snapshot().previous, Some("Latch glows"));
    assert_eq!(animator.snapshot().blend, pose.weight);

    advance(&mut animator, 0.625, &[]);
    assert_eq!(animator.snapshot().state, "Ouvrir");
    assert_eq!(animator.pose().current.seconds, 1.0);
    advance(&mut animator, 0.125, &[]);
    let pose = animator.pose();
    assert!(pose.previous.is_none());
    assert_eq!(pose.weight, 1.0);
    assert_eq!(animator.snapshot().state, "Open");
}

#[test]
fn animation_machine_preserves_the_highest_priority_press_during_a_blend() {
    let mut machine = machine();
    machine.transitions[0].blend_seconds = 0.5;
    machine.transitions.splice(
        1..2,
        [
            transition(
                "Ouvrir",
                "Latch glows",
                AnimationCondition::Pressed {
                    action: Action::Cancel,
                },
                0.0,
            ),
            transition(
                "Ouvrir",
                "Open",
                AnimationCondition::Pressed {
                    action: Action::Confirm,
                },
                0.0,
            ),
        ],
    );
    for [first, second] in [
        [Action::Confirm, Action::Cancel],
        [Action::Cancel, Action::Confirm],
    ] {
        let mut animator = Animator::new(&machine, resolve).unwrap();
        advance(&mut animator, 0.125, &[signal()]);
        advance(&mut animator, 0.125, &[first]);
        advance(&mut animator, 0.125, &[second]);
        advance(&mut animator, 0.125, &[]);
        assert_eq!(animator.snapshot().state, "Ouvrir");
        assert_eq!(animator.snapshot().blend, 0.75);
        advance(&mut animator, 0.125, &[]);
        assert_eq!(animator.snapshot().state, "Latch glows");
    }
}

#[test]
fn animation_machine_rejects_invalid_states_clips_and_conditions() {
    let valid = machine();
    let mut invalid = valid.clone();
    invalid.states[1].name = invalid.states[0].name.clone();
    assert!(invalid.validate().is_err());
    let mut invalid = valid.clone();
    invalid.initial = "unknown".into();
    assert!(invalid.validate().is_err());
    let mut invalid = valid.clone();
    invalid.transitions[1].from = "unknown".into();
    assert!(invalid.validate().is_err());
    let mut invalid = valid.clone();
    invalid.transitions[1].to = "unknown".into();
    assert!(invalid.validate().is_err());
    let mut invalid = valid.clone();
    invalid.states[1].looping = true;
    assert!(invalid.validate().is_err());
    let mut invalid = valid.clone();
    invalid.transitions[0].blend_seconds = f32::INFINITY;
    assert!(invalid.validate().is_err());
    assert!(Animator::new(&valid, |_| None).is_err());
    assert!(Animator::new(&valid, |_| Some((0, 0.0))).is_err());

    let mut action_map = ActionMap::default();
    assert!(valid.validate_actions(&action_map).is_err());
    action_map
        .named_actions
        .push(ActionName::new("transmit_signal").unwrap());
    valid.validate_actions(&action_map).unwrap();

    invalid.transitions[0] = transition(
        "Latch glows",
        "Ouvrir",
        AnimationCondition::Equals {
            variable: "latch_ready".into(),
            value: GameplayValue::Toggle(true),
        },
        0.0,
    );
    assert!(invalid.validate_values(&BTreeMap::new()).is_err());
    assert!(
        invalid
            .validate_values(&BTreeMap::from([(
                "latch_ready".into(),
                GameplayValue::Integer(1)
            )]))
            .is_err()
    );
}

#[test]
fn animation_machine_serde_round_trips_typed_conditions() {
    let mut machine = machine();
    machine.transitions.insert(
        0,
        transition(
            "Latch glows",
            "Open",
            AnimationCondition::Equals {
                variable: "latch_ready".into(),
                value: GameplayValue::Toggle(true),
            },
            0.25,
        ),
    );
    let json = serde_json::to_value(&machine).unwrap();
    assert_eq!(json["transitions"][0]["when"]["type"], "equals");
    assert_eq!(json["transitions"][1]["when"]["type"], "pressed");
    assert_eq!(json["transitions"][2]["when"]["type"], "finished");
    let reloaded = serde_json::from_value::<AnimationStateMachine>(json).unwrap();
    assert_eq!(reloaded, machine);
}
