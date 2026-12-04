use zeph_physics::MotorShape3d;

use super::*;

fn box_config() -> MotorConfig3d {
    MotorConfig3d {
        shape: MotorShape3d::Box {
            width: 0.9,
            depth: 0.3,
        },
        radius: 0.0,
        ..config()
    }
}

fn sensor(world: &mut PhysicsWorld3d, position: Vec3) -> BodyHandle {
    let body = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            position,
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape_with_sensor(
            body,
            Shape3d::Box {
                half_extents: Vec3::splat(0.03),
            },
            CollisionLayers::new(OTHER, u32::MAX),
            true,
        )
        .unwrap();
    body
}

#[test]
fn box_motor_sweeps_distinct_width_and_depth_and_detects_a_corner_sensor() {
    let mut world = world();
    let floor = floor(&mut world);
    fixed_box(
        &mut world,
        Vec3::new(1.6, 1.0, 0.0),
        Vec3::new(0.1, 1.0, 2.0),
    );
    fixed_box(
        &mut world,
        Vec3::new(0.0, 1.0, 1.6),
        Vec3::new(2.0, 1.0, 0.1),
    );
    let corner = sensor(&mut world, Vec3::new(0.42, 0.8, 0.13));
    let beyond_depth = sensor(&mut world, Vec3::new(0.0, 0.8, 0.27));
    let mut motor = CharacterMotor3d::new(box_config(), Vec3::ZERO).unwrap();
    let capsule = CharacterMotor3d::new(config(), Vec3::ZERO).unwrap();
    let overlaps = |motor: &CharacterMotor3d| {
        let mut hits = Vec::new();
        motor
            .visit_sensor_overlaps(&world, OTHER, |hit| hits.push(hit))
            .unwrap();
        hits
    };
    assert_eq!(overlaps(&motor), [corner]);
    assert_eq!(overlaps(&capsule), [beyond_depth]);

    for (direction, expected) in [(Vec2::X, 1.03), (Vec2::Y, 1.33)] {
        assert_eq!(
            motor.respawn(&world, Vec3::ZERO).unwrap().ground,
            Some(floor)
        );
        let moved = motor
            .step_root_motion(&world, direction * 4.0, false)
            .unwrap();
        assert_eq!(moved.ground, Some(floor), "{moved:?}");
        assert!(
            (moved.feet.xz().dot(direction) - expected).abs() < 0.003,
            "{moved:?}"
        );
    }
}

#[test]
fn box_motor_checks_step_tread_and_overhead_clearance() {
    for headroom in [true, false] {
        let mut world = world();
        let floor = floor(&mut world);
        let step = fixed_box(
            &mut world,
            Vec3::new(2.5, 0.115, 0.0),
            Vec3::new(1.0, 0.115, 2.0),
        );
        let config = box_config();
        if !headroom {
            fixed_box(
                &mut world,
                Vec3::new(2.5, config.height + 0.23, 0.0),
                Vec3::new(2.0, 0.15, 2.0),
            );
        }
        let mut motor = CharacterMotor3d::new(config, Vec3::ZERO).unwrap();
        assert_eq!(
            motor.respawn(&world, Vec3::ZERO).unwrap().ground,
            Some(floor)
        );
        for _ in 0..34 {
            tick(&mut world, &mut motor, Vec3::X, false);
        }
        let state = motor.state();
        if headroom {
            assert_eq!(state.ground, Some(step), "{state:?}");
            assert!(
                state.feet.x > 2.0 && (state.feet.y - 0.23 - config.skin).abs() < 0.01,
                "{state:?}"
            );
        } else {
            assert_eq!(state.ground, Some(floor), "{state:?}");
            assert!(state.feet.x < 1.1 && state.feet.y < 0.06, "{state:?}");
        }
    }
}

#[test]
fn box_motor_recovers_a_corner_overlap_and_checks_each_dimension() {
    let mut world = world();
    let floor = floor(&mut world);
    fixed_box(
        &mut world,
        Vec3::new(0.46, 0.8, 0.10),
        Vec3::new(0.04, 0.2, 0.04),
    );
    let config = box_config();
    let mut motor = CharacterMotor3d::new(config, Vec3::ZERO).unwrap();
    let state = motor.respawn(&world, Vec3::ZERO).unwrap();
    assert_eq!(state.ground, Some(floor), "{state:?}");
    assert!((state.feet.x + 0.05).abs() < 0.003, "{state:?}");

    for (width, height, depth) in [
        (config.skin * 2.0, 1.0, 1.0),
        (1.0, config.skin * 2.0, 1.0),
        (1.0, 1.0, config.skin * 2.0),
        (1.0, 1.0, f32::NAN),
        (f32::MAX, 1.0, 1.0),
    ] {
        let config = MotorConfig3d {
            shape: MotorShape3d::Box { width, depth },
            height,
            ..config
        };
        assert_eq!(config.validate(), Err(PhysicsError::InvalidMotorConfig));
    }
}

#[test]
fn box_motor_follows_platform_translation_and_keeps_a_world_aligned_corner_on_rotation() {
    let mut world = world();
    let platform = box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Kinematic,
            position: Vec3::Y,
            linear_velocity: Vec3::new(2.0, 0.6, 0.3),
            ..Default::default()
        },
        Vec3::new(1.25, 0.2, 1.25),
        WORLD,
    )
    .0;
    let config = box_config();
    let local = Vec3::new(0.1, 0.2 + config.skin, -0.2);
    let start = Vec3::Y + local;
    let mut motor = CharacterMotor3d::new(config, start).unwrap();
    assert_eq!(motor.respawn(&world, start).unwrap().ground, Some(platform));
    for _ in 0..30 {
        let state = tick(&mut world, &mut motor, Vec3::ZERO, false);
        assert_eq!(state.ground, Some(platform), "{state:?}");
        assert!(state.locomotion_delta.length() < 0.0001, "{state:?}");
        assert!(
            state
                .feet
                .abs_diff_eq(world.body_state(platform).unwrap().position + local, 0.003),
            "{state:?}"
        );
    }
    let position = world.body_state(platform).unwrap().position;
    let turn = Quat::from_rotation_y(FRAC_PI_2);
    world.set_body_pose(platform, position, turn).unwrap();
    let state = motor.step(&world, MotorIntent3d::default()).unwrap();
    assert_eq!(state.ground, Some(platform), "{state:?}");
    assert!(
        state.feet.abs_diff_eq(position + turn * local, 0.003),
        "{state:?}"
    );
    let corner = sensor(&mut world, state.feet + Vec3::new(0.42, 0.8, 0.13));
    sensor(&mut world, state.feet + Vec3::new(0.1, 0.8, 0.4));
    let mut hits = Vec::new();
    motor
        .visit_sensor_overlaps(&world, OTHER, |body| hits.push(body))
        .unwrap();
    assert_eq!(hits, [corner]);
}
