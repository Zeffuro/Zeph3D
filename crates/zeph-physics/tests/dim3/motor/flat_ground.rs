use super::*;

#[test]
fn capsule_stays_on_the_floor_along_a_box_diagonal() {
    for half_width in [16.0, 8.0] {
        walk_diagonal(half_width);
    }
}

fn walk_diagonal(half_width: f32) {
    let mut world = world();
    let floor = fixed_box(
        &mut world,
        Vec3::new(0.0, -0.2, 0.0),
        Vec3::new(half_width, 0.2, half_width),
    );
    let config = config();
    let mut motor = CharacterMotor3d::new(config, Vec3::Y * 0.050_000_012).unwrap();
    for _ in 0..9 {
        tick(&mut world, &mut motor, Vec3::ZERO, false);
    }
    assert_eq!(motor.state().ground, Some(floor));
    let direction = Vec3::new(-1.0, 0.0, -1.0).normalize();
    let mut largest_gap = 0.0_f32;
    for frame in 1..=78 {
        let state = tick(&mut world, &mut motor, direction, false);
        assert_eq!(state.ground, Some(floor), "stride {frame}: {state:?}");
        assert!(state.grounded && state.ground_normal.y > 0.99);
        largest_gap = largest_gap.max((state.feet.y - config.skin).abs());
    }
    assert!(
        largest_gap < 0.002,
        "height error {largest_gap} on {half_width}"
    );
    let expected = direction.xz() * (78.0 * config.speed * DT);
    assert!(motor.state().feet.xz().distance(expected) < 0.005);
    let jump = tick(&mut world, &mut motor, direction, true);
    assert!(!jump.grounded && jump.velocity.y > 0.0);
}

#[test]
fn resting_capsule_rejects_a_wall_and_filtered_floors() {
    let mut world = world();
    let config = MotorConfig3d {
        max_slope_angle: FRAC_PI_2 - 1.0e-6,
        ..config()
    };
    fixed_box(
        &mut world,
        Vec3::new(config.radius + config.skin * 0.5 + 0.25, 0.0, 0.0),
        Vec3::new(0.25, 4.0, 4.0),
    );
    let desc = BodyDesc3d {
        kind: BodyKind::Static,
        position: Vec3::NEG_Y,
        ..Default::default()
    };
    let half_extents = Vec3::new(4.0, 1.0, 4.0);
    box_body(&mut world, desc, half_extents, OTHER);
    let sensor = world.insert_body(desc).unwrap();
    world
        .insert_shape_with_sensor(
            sensor,
            Shape3d::Box { half_extents },
            CollisionLayers::new(WORLD, u32::MAX),
            true,
        )
        .unwrap();
    let mut motor = CharacterMotor3d::new(config, Vec3::Y * 0.01).unwrap();
    let state = tick(&mut world, &mut motor, Vec3::ZERO, true);
    assert!(!state.grounded && state.ground.is_none(), "{state:?}");
    assert!(motor.vertical_speed() < 0.0, "{state:?}");
}
