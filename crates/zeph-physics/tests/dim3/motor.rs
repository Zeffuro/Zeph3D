use std::f32::consts::FRAC_PI_2;

use glam::{Quat, Vec2, Vec3, Vec3Swizzles};
use zeph_physics::{
    BodyDesc3d, BodyHandle, BodyKind, CharacterMotor3d, CollisionLayers, MotorConfig3d,
    MotorIntent3d, MotorState3d, PhysicsError, PhysicsWorld3d, Shape3d, ShapeHandle,
};

const WORLD: u32 = 1 << 2;
const OTHER: u32 = 1 << 3;
const DT: f32 = 1.0 / 60.0;

fn world() -> PhysicsWorld3d {
    PhysicsWorld3d::new(Vec3::ZERO, DT).unwrap()
}

fn box_body(
    world: &mut PhysicsWorld3d,
    desc: BodyDesc3d,
    half_extents: Vec3,
    membership: u32,
) -> (BodyHandle, ShapeHandle) {
    let body = world.insert_body(desc).unwrap();
    let shape = world
        .insert_shape(
            body,
            Shape3d::Box { half_extents },
            CollisionLayers::new(membership, u32::MAX),
        )
        .unwrap();
    (body, shape)
}

fn fixed_box(world: &mut PhysicsWorld3d, position: Vec3, half_extents: Vec3) -> BodyHandle {
    box_body(
        world,
        BodyDesc3d {
            kind: BodyKind::Static,
            position,
            ..BodyDesc3d::default()
        },
        half_extents,
        WORLD,
    )
    .0
}

fn floor(world: &mut PhysicsWorld3d) -> BodyHandle {
    fixed_box(world, Vec3::NEG_Y, Vec3::new(12.0, 1.0, 12.0))
}

fn config() -> MotorConfig3d {
    MotorConfig3d {
        collision_mask: WORLD,
        ..MotorConfig3d::default()
    }
}

fn tick(
    world: &mut PhysicsWorld3d,
    motor: &mut CharacterMotor3d,
    movement: Vec3,
    jump: bool,
) -> MotorState3d {
    world.step();
    motor.step(world, MotorIntent3d { movement, jump }).unwrap()
}

#[test]
fn sphere_cast_queries_current_shapes_and_reports_the_swept_center() {
    let mut world = world();
    let desc = |x| BodyDesc3d {
        kind: BodyKind::Static,
        position: Vec3::X * x,
        ..BodyDesc3d::default()
    };
    let half_extents = Vec3::new(0.25, 1.0, 0.25);
    let (near, _) = box_body(&mut world, desc(1.0), half_extents, OTHER);
    let (body, shape) = box_body(&mut world, desc(3.0), half_extents, WORLD);
    let origin = Vec3::Z * 0.35;
    let cast = |world: &PhysicsWorld3d, mask| {
        world
            .sphere_cast(origin, Vec3::X * 5.0, 8.0, 0.2, mask)
            .unwrap()
    };
    assert!(
        world
            .raycast(origin, Vec3::X, 8.0, WORLD)
            .unwrap()
            .is_none()
    );
    let before_step = cast(&world, WORLD).unwrap();
    assert_eq!((before_step.body, before_step.shape), (body, shape));
    assert!((before_step.distance - (2.75 - 0.03_f32.sqrt())).abs() < 0.002);
    assert!(
        before_step
            .position
            .abs_diff_eq(origin + Vec3::X * before_step.distance, 1.0e-6)
    );
    assert!(before_step.normal.x < -0.8 && before_step.normal.z > 0.4);
    assert_eq!(cast(&world, OTHER).unwrap().body, near);
    assert!(cast(&world, 0).is_none());
    world.step();
    assert_eq!(cast(&world, WORLD), Some(before_step));

    world
        .set_body_pose(body, Vec3::X * 5.0, Quat::IDENTITY)
        .unwrap();
    assert!((cast(&world, WORLD).unwrap().distance - before_step.distance - 2.0).abs() < 0.002);
    let overlap = world
        .sphere_cast(Vec3::X * 5.0, Vec3::Y, 0.0, 0.2, WORLD)
        .unwrap()
        .unwrap();
    assert_eq!(overlap.distance, 0.0);
    world.remove_body(near).unwrap();
    assert!(cast(&world, OTHER).is_none());
    world
        .set_shape_layers(shape, CollisionLayers::new(OTHER, 0))
        .unwrap();
    assert!(cast(&world, WORLD).is_none());
    assert_eq!(cast(&world, OTHER).unwrap().body, body);
    world.remove_shape(shape).unwrap();
    assert!(cast(&world, OTHER).is_none());
}

#[test]
fn jump_respects_capsule_height_and_clears_the_ceiling_contact() {
    let mut world = world();
    let floor = floor(&mut world);
    let ceiling_bottom = 2.03;
    fixed_box(
        &mut world,
        Vec3::Y * (ceiling_bottom + 0.15),
        Vec3::new(5.0, 0.15, 5.0),
    );
    let config = config();
    let mut motor = CharacterMotor3d::new(config, Vec3::ZERO).unwrap();
    assert_eq!(
        motor.respawn(&world, Vec3::ZERO).unwrap().ground,
        Some(floor)
    );

    let jump = tick(&mut world, &mut motor, Vec3::ZERO, true);
    assert!(!jump.grounded && jump.velocity.y > 0.0);
    let airborne = (0..35)
        .map(|_| tick(&mut world, &mut motor, Vec3::ZERO, false))
        .collect::<Vec<_>>();
    let ceiling = airborne.iter().position(|state| state.hit_ceiling).unwrap();
    assert!(airborne[ceiling].feet.y + config.height <= ceiling_bottom + 0.002);
    assert!(airborne[ceiling + 1].velocity.y < 0.0);
    assert!(!airborne[ceiling + 1].hit_ceiling);
    assert_eq!(airborne.last().unwrap().ground, Some(floor));
}

#[test]
fn jump_beside_a_wall_preserves_upward_motion() {
    let mut world = world();
    floor(&mut world);
    fixed_box(
        &mut world,
        Vec3::new(0.55, 2.0, 0.0),
        Vec3::new(0.1, 2.0, 3.0),
    );
    let mut motor = CharacterMotor3d::new(config(), Vec3::ZERO).unwrap();
    for frame in 0..15 {
        let state = tick(&mut world, &mut motor, Vec3::X, frame == 0);
        assert!(!state.hit_ceiling && !state.grounded, "{state:?}");
        assert!(state.feet.x < 0.105, "{state:?}");
    }
    assert!(motor.state().feet.y > 0.8, "{:?}", motor.state());
}

fn ramp(world: &mut PhysicsWorld3d, angle: f32) -> BodyHandle {
    box_body(
        world,
        BodyDesc3d {
            kind: BodyKind::Static,
            rotation: Quat::from_rotation_z(angle),
            ..BodyDesc3d::default()
        },
        Vec3::new(8.0, 0.2, 5.0),
        WORLD,
    )
    .0
}

fn feet_on_ramp(config: MotorConfig3d, angle: f32, x: f32) -> Vec3 {
    let height = (0.2 + config.radius + config.skin) / angle.cos() - config.radius;
    Vec3::new(x, height + x * angle.tan(), 0.0)
}

#[test]
fn climbs_and_descends_walkable_slopes_and_does_not_ground_on_steep_ones() {
    let mut slope_world = world();
    let incline = 27.0_f32.to_radians();
    let ramp_body = ramp(&mut slope_world, incline);
    let config = config();
    let start = feet_on_ramp(config, incline, -1.5);
    let mut motor = CharacterMotor3d::new(config, start).unwrap();
    let normal = Quat::from_rotation_z(incline) * Vec3::Y;
    for movement in [Vec3::X, Vec3::NEG_X] {
        let initial = motor.state().feet;
        for _ in 0..55 {
            let state = tick(&mut slope_world, &mut motor, movement, false);
            assert_eq!(state.ground, Some(ramp_body), "{state:?}");
            assert!(
                state.ground_normal.dot(normal) > 0.9998,
                "{state:?}, normal {normal:?}"
            );
        }
        let delta = motor.state().feet - initial;
        assert!(delta.x * movement.x > 3.0, "{delta:?}");
        assert!(delta.y * movement.x > 1.5, "{delta:?}");
    }

    let mut steep_world = world();
    let steep = 65.0_f32.to_radians();
    ramp(&mut steep_world, steep);
    let feet = feet_on_ramp(config, steep, 0.0);
    assert!(!motor.respawn(&steep_world, feet).unwrap().grounded);
    for _ in 0..20 {
        let state = tick(&mut steep_world, &mut motor, Vec3::X, false);
        assert!(!state.grounded, "{state:?}");
    }
    assert!(motor.state().feet.y < feet.y);
}

#[test]
fn auto_step_crosses_low_wide_steps_and_stops_at_tall_or_obstructed_steps() {
    for (height, headroom) in [(0.23, true), (0.58, true), (0.23, false)] {
        let mut world = world();
        let floor = floor(&mut world);
        let step = fixed_box(
            &mut world,
            Vec3::new(2.5, height * 0.5, 0.0),
            Vec3::new(1.0, height * 0.5, 2.0),
        );
        let config = config();
        if !headroom {
            fixed_box(
                &mut world,
                Vec3::new(2.5, config.height + 0.23, 0.0),
                Vec3::new(2.0, 0.15, 2.0),
            );
        }
        let mut motor = CharacterMotor3d::new(config, Vec3::ZERO).unwrap();
        for _ in 0..34 {
            tick(&mut world, &mut motor, Vec3::X, false);
        }
        let state = motor.state();
        if height < config.step_height && headroom {
            assert_eq!(state.ground, Some(step), "{state:?}");
            assert!(
                state.feet.x > 2.0 && (state.feet.y - height - config.skin).abs() < 0.01,
                "{state:?}"
            );
        } else {
            assert_eq!(state.ground, Some(floor), "{state:?}");
            assert!(state.feet.x < 1.5 && state.feet.y < 0.06, "{state:?}");
        }
    }
}

#[test]
fn carries_an_idle_capsule_using_actual_platform_displacement() {
    let mut world = world();
    let (platform, support) = box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Kinematic,
            position: Vec3::Y,
            linear_velocity: Vec3::new(2.0, 0.8, 0.3),
            ..BodyDesc3d::default()
        },
        Vec3::new(1.0, 0.2, 1.0),
        WORLD,
    );
    let config = config();
    let initial = Vec3::new(0.1, 0.2 + config.skin, -0.2);
    let mut motor = CharacterMotor3d::new(config, Vec3::Y + initial).unwrap();
    assert_eq!(
        motor.respawn(&world, motor.state().feet).unwrap().ground,
        Some(platform)
    );
    for velocity in [
        Vec3::new(2.0, 0.8, 0.3),
        Vec3::new(-1.0, -0.6, 0.0),
        Vec3::ZERO,
    ] {
        world.set_body_linear_velocity(platform, velocity).unwrap();
        for _ in 0..30 {
            let state = tick(&mut world, &mut motor, Vec3::ZERO, false);
            assert_eq!(state.ground, Some(platform), "{state:?}");
            let local = state.feet - world.body_state(platform).unwrap().position;
            assert!(
                local.abs_diff_eq(initial, 0.003),
                "{local:?} != {initial:?}"
            );
        }
    }
    let platform_pose = world.body_state(platform).unwrap();
    let turn = Quat::from_rotation_y(FRAC_PI_2);
    world
        .set_body_pose(platform, platform_pose.position, turn)
        .unwrap();
    let rotated = motor.step(&world, MotorIntent3d::default()).unwrap();
    assert_eq!(rotated.ground, Some(platform));
    assert!(
        rotated
            .feet
            .abs_diff_eq(platform_pose.position + turn * initial, 0.003)
    );

    world
        .set_shape_layers(support, CollisionLayers::new(OTHER, u32::MAX))
        .unwrap();
    world
        .set_body_linear_velocity(platform, Vec3::X * 2.0)
        .unwrap();
    let lost = tick(&mut world, &mut motor, Vec3::ZERO, true);
    assert!(!lost.grounded);
    assert!(lost.velocity.y < 0.0 && lost.velocity.x.abs() < 0.001);
}

#[test]
fn platform_carry_stops_at_world_geometry() {
    let mut world = world();
    let (platform, _) = box_body(
        &mut world,
        BodyDesc3d {
            kind: BodyKind::Kinematic,
            linear_velocity: Vec3::X * 2.0,
            ..BodyDesc3d::default()
        },
        Vec3::new(2.0, 0.2, 1.0),
        WORLD,
    );
    fixed_box(
        &mut world,
        Vec3::new(1.5, 1.5, 0.0),
        Vec3::new(0.1, 1.3, 3.0),
    );
    let config = config();
    let feet = Vec3::Y * (0.2 + config.skin);
    let mut motor = CharacterMotor3d::new(config, feet).unwrap();
    motor.respawn(&world, feet).unwrap();
    for _ in 0..60 {
        let state = tick(&mut world, &mut motor, Vec3::ZERO, false);
        assert_eq!(state.ground, Some(platform), "{state:?}");
        assert!(!state.hit_ceiling && state.feet.x <= 1.4 - config.radius + 0.001);
    }
    assert!(motor.state().feet.x > 0.98 && motor.state().velocity.x.abs() < 0.01);
}

#[test]
fn repairs_small_spawn_overlap_and_rejects_bad_requests_atomically() {
    let mut world = world();
    let floor = floor(&mut world);
    let config = config();
    let blocked = Vec3::new(4.0, 2.0, 0.0);
    let obstruction = fixed_box(&mut world, blocked, Vec3::splat(1.5));
    let mut motor = CharacterMotor3d::new(config, Vec3::ZERO).unwrap();
    let repaired = motor.respawn(&world, Vec3::NEG_Y * 0.08).unwrap();
    assert_eq!(repaired.ground, Some(floor));
    assert!((repaired.feet.y - config.skin).abs() < 0.002);
    assert_eq!(
        motor.respawn(&world, blocked),
        Err(PhysicsError::CharacterOverlap)
    );
    assert_eq!(
        motor.respawn(&world, Vec3::NAN),
        Err(PhysicsError::InvalidPose)
    );
    assert_eq!(
        motor.step(
            &world,
            MotorIntent3d {
                movement: Vec3::NAN,
                jump: true
            }
        ),
        Err(PhysicsError::InvalidMotorIntent),
    );
    assert_eq!(motor.state(), repaired);
    world
        .set_body_pose(obstruction, Vec3::Y, Quat::IDENTITY)
        .unwrap();
    assert_eq!(
        motor.step(&world, MotorIntent3d::default()),
        Err(PhysicsError::CharacterOverlap)
    );
    assert_eq!(motor.state(), repaired);
    world.remove_body(obstruction).unwrap();
    assert_eq!(
        tick(&mut world, &mut motor, Vec3::Z, false).ground,
        Some(floor)
    );

    for invalid in [
        MotorConfig3d {
            height: config.radius,
            ..config
        },
        MotorConfig3d {
            max_slope_angle: FRAC_PI_2,
            ..config
        },
        MotorConfig3d {
            skin: 0.0,
            ..config
        },
        MotorConfig3d {
            gravity: f32::NAN,
            ..config
        },
        MotorConfig3d {
            speed: f32::MAX,
            ..config
        },
    ] {
        assert!(matches!(
            CharacterMotor3d::new(invalid, Vec3::ZERO),
            Err(PhysicsError::InvalidMotorConfig)
        ));
    }
    for (direction, distance, radius) in [
        (Vec3::ZERO, 1.0, 0.2),
        (Vec3::X, -1.0, 0.2),
        (Vec3::X, 1.0, 0.0),
    ] {
        assert_eq!(
            world.sphere_cast(Vec3::ZERO, direction, distance, radius, WORLD),
            Err(PhysicsError::InvalidShapeCast)
        );
    }
}

#[test]
fn root_motion_sweeps_displacement_and_rejects_invalid_requests_atomically() {
    let mut world = world();
    let floor = floor(&mut world);
    fixed_box(
        &mut world,
        Vec3::new(1.5, 1.5, 0.0),
        Vec3::new(0.1, 1.5, 3.0),
    );
    let config = MotorConfig3d {
        speed: 0.0,
        ..config()
    };
    let mut motor = CharacterMotor3d::new(config, Vec3::ZERO).unwrap();
    let spawn = motor.respawn(&world, Vec3::ZERO).unwrap();
    let displacement = Vec2::new(0.3, 0.5);
    world.step();
    let clear = motor.step_root_motion(&world, displacement, false).unwrap();
    assert_eq!(clear.ground, Some(floor));
    assert!(
        (clear.feet - spawn.feet)
            .xz()
            .abs_diff_eq(displacement, 0.001)
    );

    world.step();
    let blocked = motor
        .step_root_motion(&world, Vec2::X * 3.0, false)
        .unwrap();
    assert_eq!(blocked.ground, Some(floor));
    assert!((blocked.feet.x - (1.4 - config.radius - config.skin)).abs() < 0.002);

    for invalid in [Vec2::NAN, Vec2::splat(f32::MAX)] {
        assert_eq!(
            motor.step_root_motion(&world, invalid, true),
            Err(PhysicsError::InvalidMotorIntent)
        );
        assert_eq!(motor.state(), blocked);
    }
    world.step();
    let jump = motor.step_root_motion(&world, Vec2::ZERO, true).unwrap();
    assert!(!jump.grounded && jump.velocity.y > 0.0);
}

#[test]
fn root_motion_follows_a_flat_deck_and_slides_along_a_wall() {
    let mut world = world();
    let floor = fixed_box(
        &mut world,
        Vec3::new(0.0, -0.22, -1.6),
        Vec3::new(4.5, 0.22, 6.0),
    );
    fixed_box(
        &mut world,
        Vec3::new(0.0, 0.69, -2.55),
        Vec3::new(1.32, 0.69, 0.20),
    );
    fixed_box(
        &mut world,
        Vec3::new(-2.2, 0.10, -1.75),
        Vec3::new(0.55, 0.10, 0.55),
    );
    let config = MotorConfig3d {
        height: 1.5,
        radius: 0.28,
        step_height: 0.29,
        speed: 3.6,
        ..config()
    };
    let spawn = Vec3::new(0.0, 0.02, 2.2);
    let mut motor = CharacterMotor3d::new(config, spawn).unwrap();
    motor.respawn(&world, spawn).unwrap();

    let keys = [(0.0_f32, 0.0_f32), (0.25, 0.36), (0.55, 1.27), (1.0, 2.16)];
    let stride = |tick: u32| {
        let phase = f64::from(tick % 60);
        let next = keys.partition_point(|(time, _)| f64::from(*time) * 60.0 <= phase);
        let (start, from) = keys[next - 1];
        let (end, to) = keys[next];
        let start = f64::from(start) * 60.0;
        let end = f64::from(end) * 60.0;
        let fraction = (phase - start) / (end - start);
        f64::from(tick / 60) * f64::from(keys[3].1)
            + f64::from(from) * (1.0 - fraction)
            + f64::from(to) * fraction
    };
    let mut step = |motor: &mut CharacterMotor3d, displacement| {
        world.step();
        let state = motor.step_root_motion(&world, displacement, false).unwrap();
        assert_eq!(state.ground, Some(floor), "{state:?}");
        state
    };
    for frame in 1..=60 {
        step(
            &mut motor,
            Vec2::NEG_Y * (stride(frame) - stride(frame - 1)) as f32,
        );
    }
    let clear = step(&mut motor, Vec2::ZERO);
    assert!((clear.feet.z - (spawn.z - 2.16)).abs() < 0.002, "{clear:?}");
    for frame in 61..=212 {
        step(
            &mut motor,
            Vec2::NEG_Y * (stride(frame) - stride(frame - 1)) as f32 * 0.75,
        );
    }
    let blocked = motor.state();
    assert!(
        (blocked.feet.z - (-2.35 + config.radius + config.skin)).abs() < 0.002,
        "{blocked:?}"
    );
    let sideways = Vec2::X * (0.89 / 27.0 * 0.75);
    for _ in 0..11 {
        step(&mut motor, sideways);
    }
    let slid = step(&mut motor, Vec2::ZERO);
    assert!(
        (slid.feet.x - blocked.feet.x - sideways.x * 11.0).abs() < 0.002,
        "{slid:?}"
    );
    assert!((slid.feet.z - blocked.feet.z).abs() < 0.002, "{slid:?}");
}

#[test]
fn root_motion_applies_gravity_on_the_tick_it_leaves_a_ledge() {
    let mut world = world();
    fixed_box(&mut world, Vec3::NEG_Y, Vec3::ONE);
    let config = config();
    let mut motor = CharacterMotor3d::new(config, Vec3::ZERO).unwrap();
    let spawn = motor.respawn(&world, Vec3::ZERO).unwrap();
    assert!(spawn.grounded);

    world.step();
    let falling = motor
        .step_root_motion(&world, Vec2::X * 2.0, false)
        .unwrap();
    assert!(!falling.grounded);
    assert!((falling.feet.x - 2.0).abs() < 0.001);
    assert!((falling.feet.y - (spawn.feet.y - config.gravity * DT * DT)).abs() < 0.001);
}

#[test]
fn replays_fixed_ticks_and_clamps_analog_diagonal_input() {
    fn replay() -> Vec<(Vec3, Vec3, Vec3, bool, bool)> {
        let mut world = world();
        floor(&mut world);
        let mut motor = CharacterMotor3d::new(config(), Vec3::ZERO).unwrap();
        (0..120)
            .map(|frame| {
                let movement = match frame {
                    0..40 => Vec3::new(1.0, 0.0, 1.0),
                    40..80 => Vec3::X * 0.5,
                    _ => Vec3::ZERO,
                };
                let state = tick(&mut world, &mut motor, movement, frame == 10);
                (
                    state.feet,
                    state.velocity,
                    state.ground_normal,
                    state.grounded,
                    state.hit_ceiling,
                )
            })
            .collect()
    }

    let first = replay();
    assert_eq!(first, replay());
    let diagonal = first[35].1.with_y(0.0).length();
    assert!((diagonal - config().speed).abs() < 0.02);
    let analog = first[50].1.with_y(0.0).length();
    assert!((analog - config().speed * 0.5).abs() < 0.02);
    assert!(first.last().unwrap().3);
}
