use super::*;

#[test]
fn platform_launch_retains_momentum_between_airborne_ticks() {
    check_platform_launch(Vec3::new(2.0, 0.6, -1.0), Vec3::ZERO);
    check_platform_launch(Vec3::new(2.0, -0.6, -1.0), -0.01 * Vec3::X);
}

fn check_platform_launch(carry: Vec3, landing_input: Vec3) {
    let mut world = world();
    let floor = floor(&mut world);
    let (platform, _) = box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Kinematic,
            position: Vec3::Y,
            linear_velocity: carry,
            ..BodyDesc3d::default()
        },
        Vec3::new(1.0, 0.2, 1.0),
        WORLD,
    );
    let config = config();
    let spawn = Vec3::Y * (1.2 + config.skin);
    let mut motor = CharacterMotor3d::new(config, spawn).unwrap();
    assert_eq!(motor.respawn(&world, spawn).unwrap().ground, Some(platform));
    let supported = tick(&mut world, &mut motor, Vec3::ZERO, false);
    let launch = tick(&mut world, &mut motor, Vec3::ZERO, true);
    let dt = world.fixed_dt();
    let expected = carry + config.jump_speed * Vec3::Y;
    assert!(
        !launch.grounded && launch.velocity.abs_diff_eq(expected, 0.012),
        "{launch:?}"
    );
    assert!((launch.feet - supported.feet).abs_diff_eq(expected * dt, 0.0002));
    assert_eq!(launch.locomotion_delta, Vec2::ZERO);

    world.set_body_linear_velocity(platform, -carry).unwrap();
    for frame in 1..=4 {
        let air = tick(&mut world, &mut motor, Vec3::ZERO, false);
        let expected = launch.velocity - config.gravity * dt * frame as f32 * Vec3::Y;
        assert!(
            !air.grounded && air.velocity.abs_diff_eq(expected, 0.004),
            "frame {frame}: {air:?}"
        );
        assert!(
            (motor.vertical_speed() - air.velocity.y).abs() < 0.004,
            "{air:?}"
        );
    }

    let landed = (0..100)
        .map(|_| tick(&mut world, &mut motor, landing_input, false))
        .find(|state| state.grounded)
        .expect("land on the floor");
    assert_eq!(landed.ground, Some(floor));
    assert!(landed.velocity.x > 1.0, "{landed:?}");
    let expected_stride = landing_input.xz() * (config.speed * dt);
    assert!(
        landed.locomotion_delta.abs_diff_eq(expected_stride, 0.0001),
        "{landed:?}"
    );
    let stopped = tick(&mut world, &mut motor, Vec3::ZERO, false);
    assert!(
        stopped.velocity.xz().abs_diff_eq(Vec2::ZERO, 0.001),
        "{stopped:?}"
    );
}

#[test]
fn platform_launch_uses_rotation_at_the_feet_with_root_motion() {
    let mut world = world();
    let (platform, _) = box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Kinematic,
            ..BodyDesc3d::default()
        },
        Vec3::new(2.0, 0.2, 2.0),
        WORLD,
    );
    let config = config();
    let spawn = Vec3::new(1.0, 0.2 + config.skin, 0.5);
    let mut motor = CharacterMotor3d::new(config, spawn).unwrap();
    let supported = motor.respawn(&world, spawn).unwrap();
    assert_eq!(supported.ground, Some(platform));

    let turn = Quat::from_rotation_y(0.05);
    world.set_body_pose(platform, Vec3::ZERO, turn).unwrap();
    let launch = motor.step_root_motion(&world, Vec2::ZERO, true).unwrap();
    let carry = (turn * supported.feet - supported.feet).xz();
    assert!(!launch.grounded, "{launch:?}");
    assert!(
        (launch.feet - supported.feet)
            .xz()
            .abs_diff_eq(carry, 0.0001)
    );

    let stride = Vec2::new(0.0, 0.03);
    let air = motor.step_root_motion(&world, stride, false).unwrap();
    assert!(
        (air.feet - launch.feet)
            .xz()
            .abs_diff_eq(carry + stride, 0.0001)
    );
    motor.respawn(&world, supported.feet + Vec3::Y).unwrap();
    let reset = motor.step_root_motion(&world, Vec2::ZERO, false).unwrap();
    assert!(reset.velocity.xz().abs_diff_eq(Vec2::ZERO, 0.001));
}

#[test]
fn platform_launch_stops_into_a_ceiling_and_wall_but_keeps_tangent_motion() {
    let mut world = world();
    box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Kinematic,
            linear_velocity: Vec3::new(2.0, 0.6, 1.0),
            ..BodyDesc3d::default()
        },
        Vec3::new(2.0, 0.2, 2.0),
        WORLD,
    );
    let ceiling = fixed_box(
        &mut world,
        Vec3::new(0.0, 2.3, 0.0),
        Vec3::new(2.0, 0.2, 2.0),
    );
    let wall = fixed_box(
        &mut world,
        Vec3::new(0.55, 1.2, 0.0),
        Vec3::new(0.1, 1.0, 2.0),
    );
    let config = config();
    let spawn = Vec3::Y * (0.2 + config.skin);
    let mut motor = CharacterMotor3d::new(config, spawn).unwrap();
    assert!(motor.respawn(&world, spawn).unwrap().grounded);

    let launch = tick(&mut world, &mut motor, Vec3::ZERO, true);
    assert!(!launch.grounded && !launch.hit_ceiling, "{launch:?}");
    let head_contact = tick(&mut world, &mut motor, Vec3::ZERO, false);
    assert!(head_contact.hit_ceiling, "{head_contact:?}");
    assert_eq!(motor.vertical_speed(), 0.0);
    world.remove_body(ceiling).unwrap();

    let wall_contact = tick(&mut world, &mut motor, Vec3::ZERO, false);
    assert!(wall_contact.velocity.x < 1.5, "{wall_contact:?}");
    assert!(!wall_contact.grounded && wall_contact.velocity.y < 0.0);
    world.remove_body(wall).unwrap();

    let tangent = tick(&mut world, &mut motor, Vec3::ZERO, false);
    assert!(!tangent.grounded && tangent.velocity.y < 0.0, "{tangent:?}");
    assert!(
        tangent.velocity.xz().abs_diff_eq(Vec2::Y, 0.01),
        "{tangent:?}"
    );
}
