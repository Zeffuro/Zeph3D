use super::*;

#[test]
fn rigid_body_3d_falling_prop_recovery_preserves_sweeps_masks_and_sensors() {
    let mut world = PhysicsWorld3d::new(Vec3::NEG_Y * 9.81, DT).unwrap();
    let floor = floor(&mut world);
    let (crate_body, _) = box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Dynamic,
            position: Vec3::Y * 4.0,
            ..Default::default()
        },
        Vec3::new(2.0, 0.45, 2.0),
        WORLD,
    );
    let (side_prop, _) = box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Dynamic,
            position: Vec3::new(2.65, 1.2, 0.0),
            ..Default::default()
        },
        Vec3::new(0.25, 1.2, 0.75),
        WORLD,
    );
    let sensor = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            position: Vec3::Y,
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape_with_sensor(
            sensor,
            Shape3d::Box {
                half_extents: Vec3::new(0.75, 1.0, 0.75),
            },
            CollisionLayers::new(OTHER, u32::MAX),
            true,
        )
        .unwrap();

    let config = config();
    let start = Vec3::Y * config.skin;
    let mut motor = CharacterMotor3d::new(config, start).unwrap();
    let nearby_start = start + Vec3::X * 5.0;
    let mut nearby = CharacterMotor3d::new(config, nearby_start).unwrap();
    assert_eq!(motor.respawn(&world, start).unwrap().ground, Some(floor));
    nearby.respawn(&world, nearby_start).unwrap();
    for _ in 0..120 {
        world.step();
        motor.step(&world, MotorIntent3d::default()).unwrap();
        nearby.step(&world, MotorIntent3d::default()).unwrap();
    }

    assert!(world.body_state(crate_body).unwrap().position.y < 0.48);
    assert_eq!(motor.state().ground, Some(floor));
    assert!(
        motor.state().feet.abs_diff_eq(start, 0.003),
        "{:?}",
        motor.state()
    );
    assert_eq!(nearby.state().ground, Some(floor));
    assert!(nearby.state().feet.abs_diff_eq(nearby_start, 0.003));
    let mut observed = Vec::new();
    motor
        .visit_sensor_overlaps(&world, WORLD, |body| observed.push(body))
        .unwrap();
    assert!(observed.is_empty());
    motor
        .visit_sensor_overlaps(&world, OTHER, |body| observed.push(body))
        .unwrap();
    assert_eq!(observed, [sensor]);

    for _ in 0..55 {
        world.step();
        motor
            .step_root_motion(&world, Vec2::X * 0.05, false)
            .unwrap();
    }
    let final_state = motor.state();
    assert_eq!(final_state.ground, Some(floor));
    assert!(
        (1.85..2.05).contains(&final_state.feet.x),
        "{final_state:?}"
    );
    assert!(world.body_state(side_prop).unwrap().position.x > 2.6);
}
