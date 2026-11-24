use super::*;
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
