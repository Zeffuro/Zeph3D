use super::*;

#[test]
fn first_person_places_the_camera_at_the_eye_and_clamps_scaled_input() {
    let config = CameraRigConfig {
        pitch: 0.0,
        auto_orbit_degrees_per_second: 90.0,
        look: CameraLook {
            perspective: CameraPerspective::FirstPerson,
            sensitivity: 2.0,
            pitch_limits: [-0.3, 0.4],
            ..CameraLook::default()
        },
        ..CameraRigConfig::default()
    };
    let feet = Vec3::new(1.0, 2.0, 3.0);
    let mut camera = CameraRig::new(config, feet).unwrap();
    camera
        .step::<Infallible>(feet, Vec2::ZERO, 1.0 / 60.0, |_| {
            panic!("First person has no obstruction arm")
        })
        .unwrap();
    assert_eq!(camera.yaw(), config.yaw);
    camera
        .step::<Infallible>(feet, Vec2::new(0.25, 0.3), 1.0 / 60.0, |_| {
            panic!("First person has no obstruction arm")
        })
        .unwrap();
    assert_eq!(camera.eye(), feet + Vec3::Y * config.target_height);
    assert_eq!(camera.distance(), 0.0);
    assert!(!camera.obstructed());
    assert!((camera.yaw() - 0.5).abs() < 1e-6);
    assert!((camera.pitch() - 0.4).abs() < 1e-6);
}
use std::{convert::Infallible, f32::consts::FRAC_PI_2};

fn clear(_: CameraCast) -> Result<Option<f32>, Infallible> {
    Ok(None)
}

fn visible(_: Vec3, _: InteractionCandidate<u32>) -> Result<bool, Infallible> {
    Ok(true)
}

#[test]
fn camera_follows_and_orbits_with_a_unit_query_direction() {
    let config = CameraRigConfig {
        pitch: 0.0,
        ..CameraRigConfig::default()
    };
    let mut camera = CameraRig::new(config, Vec3::ZERO).unwrap();
    assert_eq!(camera.facing(), Vec3::NEG_Z);
    let feet = Vec3::new(1.0, 2.0, 3.0);
    camera
        .step(feet, Vec2::new(FRAC_PI_2, 0.0), 1.0 / 60.0, |cast| {
            assert_eq!(cast.origin, feet + Vec3::Y * config.target_height);
            assert!(cast.direction.abs_diff_eq(Vec3::NEG_X, 1e-6));
            assert_eq!(cast.radius, config.collision_radius);
            assert_eq!(cast.distance, config.distance);
            Ok::<_, Infallible>(None)
        })
        .unwrap();
    assert!(camera.facing().abs_diff_eq(Vec3::X, 1e-6));
    assert!(
        camera
            .eye()
            .abs_diff_eq(camera.target() - Vec3::X * config.distance, 1e-6)
    );
    camera
        .step(feet, Vec2::splat(f32::MAX), 1.0 / 60.0, clear)
        .unwrap();
    assert_eq!(camera.pitch(), MAX_PITCH);
    assert!(camera.direction().is_normalized());
    assert!(camera.yaw().abs() <= std::f32::consts::PI);
}

#[test]
fn automatic_camera_orbit_uses_fixed_time_and_keeps_manual_input() {
    let dt = 1.0 / 60.0;
    for speed in [0.0, -90.0, 90.0] {
        let config = CameraRigConfig {
            auto_orbit_degrees_per_second: speed,
            ..CameraRigConfig::default()
        };
        let mut camera = CameraRig::new(config, Vec3::ZERO).unwrap();
        for _ in 0..60 {
            camera.step(Vec3::ZERO, Vec2::ZERO, dt, clear).unwrap();
        }
        assert!((camera.yaw() - speed.to_radians()).abs() < 1e-5);
        let yaw = camera.yaw();
        camera.snap(Vec3::X, clear).unwrap();
        assert_eq!(camera.yaw(), yaw);
        camera
            .step(Vec3::X, Vec2::new(0.3, 0.1), dt, clear)
            .unwrap();
        assert!((camera.yaw() - (yaw + 0.3 + speed.to_radians() * dt)).abs() < 1e-5);
        assert!((camera.pitch() - (config.pitch + 0.1)).abs() < 1e-6);
    }
    assert!(
        CameraRigConfig {
            auto_orbit_degrees_per_second: f32::NAN,
            ..CameraRigConfig::default()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn camera_retracts_immediately_and_damps_clearance_recovery() {
    let config = CameraRigConfig::default();
    let mut camera = CameraRig::new(config, Vec3::ZERO).unwrap();
    let hit = |_: CameraCast| Ok::<_, Infallible>(Some(0.0));
    camera
        .step(Vec3::ZERO, Vec2::ZERO, 1.0 / 60.0, hit)
        .unwrap();
    assert_eq!(camera.eye(), camera.target());
    assert!(camera.direction().is_normalized());

    let mut single = camera;
    single.step(Vec3::ZERO, Vec2::ZERO, 0.1, clear).unwrap();
    camera.step(Vec3::ZERO, Vec2::ZERO, 0.05, clear).unwrap();
    assert!(camera.distance() > 0.0 && camera.distance() < single.distance());
    camera.step(Vec3::ZERO, Vec2::ZERO, 0.05, clear).unwrap();
    assert!((camera.distance() - single.distance()).abs() < 1e-6);
    assert!(camera.distance() < config.distance);

    camera
        .step(Vec3::ZERO, Vec2::new(0.7, -0.2), 0.05, hit)
        .unwrap();
    let direction = camera.direction();
    camera.snap(Vec3::X * 100.0, clear).unwrap();
    assert_eq!(
        camera.target(),
        Vec3::X * 100.0 + Vec3::Y * config.target_height
    );
    assert_eq!(camera.distance(), config.distance);
    assert_eq!(camera.direction(), direction);
}

#[test]
fn camera_keeps_previous_pose_on_failed_query_or_invalid_input() {
    let mut camera = CameraRig::new(CameraRigConfig::default(), Vec3::ZERO).unwrap();
    let original = camera;
    assert_eq!(
        camera.step(Vec3::X, Vec2::ONE, 0.25, |_| Err("stale query")),
        Err(CameraStepError::Cast("stale query"))
    );
    assert_eq!(camera, original);
    for distance in [-0.01, f32::NAN, original.distance() + 1.0] {
        assert_eq!(
            camera.step(Vec3::X, Vec2::ONE, 0.25, |_| Ok::<_, Infallible>(Some(
                distance
            ))),
            Err(CameraStepError::ObstructionDistance)
        );
        assert_eq!(camera, original);
    }
    assert_eq!(
        camera.step(
            Vec3::X,
            Vec2::NAN,
            1.0,
            |_| -> Result<Option<f32>, Infallible> {
                panic!("invalid orbit reached terrain query")
            }
        ),
        Err(CameraStepError::Input(CharacterError::CameraInput))
    );
    assert_eq!(camera, original);
}

fn ledge_camera() -> CameraRigConfig {
    CameraRigConfig {
        distance: 4.0,
        target_height: 1.05,
        yaw: 0.42,
        obstruction: CameraObstruction::RaiseCamera,
        ..CameraRigConfig::default()
    }
}

fn ledge(cast: CameraCast) -> Result<Option<f32>, Infallible> {
    let edge = 0.72 / cast.direction.dot(camera_direction(0.42, 0.0));
    Ok((edge < cast.distance && cast.direction.y * edge < 0.4).then_some(edge))
}

#[test]
fn raised_camera_preserves_yaw_and_recovers_the_requested_pitch() {
    let config = ledge_camera();
    let mut camera = CameraRig::new(config, Vec3::ZERO).unwrap();
    let orbit = Vec2::new(0.05, 0.06);
    camera.step(Vec3::ZERO, orbit, 1.0 / 60.0, ledge).unwrap();
    let requested = config.pitch + orbit.y;
    assert!(camera.obstructed());
    assert_eq!(camera.distance(), config.distance);
    assert_eq!(camera.yaw(), config.yaw + orbit.x);
    assert!(camera.pitch() > requested);
    assert!(
        camera
            .facing()
            .abs_diff_eq(-camera_direction(camera.yaw(), 0.0), 1e-6)
    );
    assert!(
        camera
            .eye()
            .abs_diff_eq(camera.target() + camera.direction() * config.distance, 1e-6)
    );

    let raised_pitch = camera.pitch();
    let mut single_step = camera;
    single_step
        .step(Vec3::ZERO, Vec2::ZERO, 0.1, clear)
        .unwrap();
    camera.step(Vec3::ZERO, Vec2::ZERO, 0.05, clear).unwrap();
    assert!(camera.pitch() < raised_pitch && camera.pitch() > single_step.pitch());
    camera.step(Vec3::ZERO, Vec2::ZERO, 0.05, clear).unwrap();
    assert!(camera.eye().abs_diff_eq(single_step.eye(), 1e-6));
    assert!(!camera.obstructed());
    for _ in 0..120 {
        let previous = camera.pitch();
        camera
            .step(Vec3::ZERO, Vec2::ZERO, 1.0 / 60.0, clear)
            .unwrap();
        assert!(camera.eye().is_finite() && camera.direction().is_normalized());
        assert!((requested..=previous).contains(&camera.pitch()));
    }
    assert!((camera.pitch() - requested).abs() < 1e-6);
    camera.snap(Vec3::X, clear).unwrap();
    assert_eq!(camera.pitch(), requested);
}

#[test]
fn raised_camera_pulls_in_when_a_wall_or_ceiling_blocks_alternates() {
    let config = ledge_camera();
    let mut legacy = CameraRig::new(
        CameraRigConfig {
            obstruction: CameraObstruction::PullIn,
            ..config
        },
        Vec3::ZERO,
    )
    .unwrap();
    let mut raised = CameraRig::new(config, Vec3::ZERO).unwrap();
    let wall = |cast: CameraCast| {
        let distance = 0.72 / cast.direction.dot(camera_direction(config.yaw, 0.0));
        Ok::<_, Infallible>((distance < cast.distance).then_some(distance))
    };
    let overhang = |cast: CameraCast| {
        let ceiling_hit = 0.6 / cast.direction.y;
        Ok::<_, Infallible>(
            ledge(cast)?
                .into_iter()
                .chain([ceiling_hit])
                .min_by(f32::total_cmp),
        )
    };
    for cast in [&wall as &dyn Fn(CameraCast) -> _, &overhang] {
        raised.snap(Vec3::ZERO, ledge).unwrap();
        assert_eq!(raised.distance(), config.distance);
        let mut legacy_casts = 0;
        legacy
            .step(Vec3::ZERO, Vec2::ZERO, 1.0 / 60.0, |query| {
                legacy_casts += 1;
                cast(query)
            })
            .unwrap();
        raised
            .step(Vec3::ZERO, Vec2::ZERO, 1.0 / 60.0, cast)
            .unwrap();
        assert_eq!(legacy_casts, 1);
        assert!(raised.obstructed() && legacy.obstructed());
        assert_eq!(raised.eye(), legacy.eye());
        assert_eq!(raised.distance(), legacy.distance());
        assert_eq!(raised.pitch(), legacy.pitch());
    }
}

#[test]
fn raised_camera_checks_the_actual_recovery_angle() {
    let config = ledge_camera();
    let mut camera = CameraRig::new(config, Vec3::ZERO).unwrap();
    camera.snap(Vec3::ZERO, ledge).unwrap();
    let raised_pitch = camera.pitch();
    let mut checked = Vec::new();
    camera
        .step(Vec3::ZERO, Vec2::ZERO, 1.0 / 60.0, |cast| {
            checked.push(cast.direction);
            Ok::<_, Infallible>((cast.direction.y > config.pitch.sin()).then_some(0.5))
        })
        .unwrap();
    assert_eq!(checked.len(), 2);
    assert!((config.pitch.sin()..raised_pitch.sin()).contains(&checked[1].y));
    assert_eq!(camera.direction(), checked[0]);
    assert_eq!(camera.pitch(), config.pitch);
    assert_eq!(camera.distance(), config.distance);
}

#[test]
fn raised_camera_keeps_previous_state_when_an_alternate_cast_fails() {
    let config = ledge_camera();
    let mut camera = CameraRig::new(config, Vec3::ZERO).unwrap();
    let original = camera;
    let mut calls = 0;
    let result = camera.step(Vec3::X, Vec2::splat(0.1), 1.0 / 60.0, |_| {
        calls += 1;
        if calls == 1 {
            Ok(Some(0.75))
        } else {
            Err("stale alternate query")
        }
    });
    assert_eq!(result, Err(CameraStepError::Cast("stale alternate query")));
    assert_eq!(calls, 2);
    assert_eq!(camera, original);

    camera.snap(Vec3::ZERO, ledge).unwrap();
    let original = camera;
    let result = camera.step(Vec3::X, Vec2::ZERO, 1.0 / 60.0, |cast| {
        Ok::<_, Infallible>((cast.direction.y > config.pitch.sin()).then_some(f32::NAN))
    });
    assert_eq!(result, Err(CameraStepError::ObstructionDistance));
    assert_eq!(camera, original);
}

#[test]
fn interaction_filters_range_facing_and_visibility_before_selecting() {
    let interaction = Interaction::new(InteractionConfig {
        range: 3.0,
        min_facing_dot: Some(0.5),
    })
    .unwrap();
    let candidates = [
        InteractionCandidate {
            id: 8,
            position: Vec3::Z * -3.001,
        },
        InteractionCandidate {
            id: 9,
            position: Vec3::Z,
        },
        InteractionCandidate {
            id: 5,
            position: Vec3::Z * -0.5,
        },
        InteractionCandidate {
            id: 4,
            position: Vec3::Z * -3.0,
        },
        InteractionCandidate {
            id: 3,
            position: Vec3::Z * -3.0,
        },
    ];
    let select = |pressed, candidates| {
        interaction.request(
            pressed,
            Vec3::ZERO,
            Vec3::NEG_Z,
            candidates,
            |origin, candidate| {
                assert!(pressed);
                assert_eq!(origin, Vec3::ZERO);
                assert!([3, 4, 5].contains(&candidate.id));
                Ok::<_, Infallible>(candidate.id != 5)
            },
        )
    };
    assert_eq!(select(true, candidates), Ok(Some(3)));
    let mut reversed = candidates;
    reversed.reverse();
    assert_eq!(select(true, reversed), Ok(Some(3)));
    assert_eq!(select(false, candidates), Ok(None));
    assert_eq!(
        interaction.request(true, Vec3::ZERO, Vec3::ZERO, candidates, visible),
        Ok(None)
    );
    assert_eq!(
        interaction.request(true, Vec3::ZERO, Vec3::NEG_Z, candidates, |_, _| Err(
            "LOS failed"
        )),
        Err("LOS failed")
    );
}

#[test]
fn respawn_keeps_the_last_valid_checkpoint() {
    let config = RespawnConfig { kill_plane: -2.0 };
    assert_eq!(
        Respawn::new(config, Vec3::Y * -3.0),
        Err(CharacterError::Checkpoint)
    );
    let mut respawn = Respawn::new(config, Vec3::ZERO).unwrap();
    let checkpoint = Vec3::new(1.0, 2.0, 3.0);
    respawn.set_checkpoint(checkpoint).unwrap();
    for invalid in [Vec3::NAN, Vec3::Y * -3.0] {
        assert_eq!(
            respawn.set_checkpoint(invalid),
            Err(CharacterError::Checkpoint)
        );
        assert_eq!(respawn.checkpoint(), checkpoint);
        assert_eq!(respawn.destination(invalid, false), Some(checkpoint));
    }
    assert_eq!(respawn.destination(Vec3::Y * -2.0, false), None);
    assert_eq!(respawn.destination(Vec3::ZERO, true), Some(checkpoint));
}

#[test]
fn rejects_invalid_authored_behavior_settings() {
    let camera = CameraRigConfig {
        collision_radius: 0.0,
        ..CameraRigConfig::default()
    };
    assert_eq!(
        CameraRig::new(camera, Vec3::ZERO),
        Err(CharacterError::Setting("collision_radius"))
    );
    let interaction = InteractionConfig {
        min_facing_dot: Some(1.01),
        ..InteractionConfig::default()
    };
    assert_eq!(
        Interaction::new(interaction),
        Err(CharacterError::Setting("min_facing_dot"))
    );
    assert_eq!(
        Respawn::new(
            RespawnConfig {
                kill_plane: f32::NEG_INFINITY
            },
            Vec3::ZERO
        ),
        Err(CharacterError::Setting("kill_plane"))
    );
}
