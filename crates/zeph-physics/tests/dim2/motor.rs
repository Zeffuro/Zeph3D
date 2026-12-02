use glam::Vec2;
use zeph_physics::{
    BodyDesc2d, BodyHandle, BodyKind, CollisionLayers, ContactKind, PhysicsError, PhysicsWorld2d,
    Shape2d, ShapeHandle,
};

const BALL: Shape2d = Shape2d::Ball { radius: 0.25 };
const WALL: Shape2d = Shape2d::Box {
    half_extents: Vec2::new(0.125, 8.0),
};

fn new_world() -> PhysicsWorld2d {
    PhysicsWorld2d::new(Vec2::ZERO, 1.0 / 60.0).unwrap()
}

fn body(world: &mut PhysicsWorld2d, kind: BodyKind, position: Vec2) -> BodyHandle {
    world
        .insert_body(BodyDesc2d {
            kind,
            position,
            ..Default::default()
        })
        .unwrap()
}

fn mover(world: &mut PhysicsWorld2d, layers: CollisionLayers) -> (BodyHandle, ShapeHandle) {
    let body = body(world, BodyKind::Kinematic, Vec2::ZERO);
    let shape = world.insert_shape(body, BALL, layers).unwrap();
    (body, shape)
}

#[test]
fn circle_sweeps_against_a_thin_wall_then_slides_and_separates() {
    let mut world = new_world();
    let (player, shape) = mover(&mut world, CollisionLayers::ALL);
    let wall = body(&mut world, BodyKind::Static, Vec2::X);
    world
        .insert_shape(wall, WALL, CollisionLayers::ALL)
        .unwrap();

    let delta = world
        .move_and_slide(player, shape, Vec2::new(12.0, 2.0))
        .unwrap();
    assert!((0.623..0.625).contains(&delta.x), "{delta:?}");
    assert!((delta.y - 2.0).abs() < 0.002, "{delta:?}");
    assert_eq!(world.body_state(player).unwrap().position, delta);
    world.step();

    let along = world
        .move_and_slide(player, shape, Vec2::new(1.0, 0.5))
        .unwrap();
    assert!(along.x.abs() < 0.002, "{along:?}");
    assert!((along.y - 0.5).abs() < 0.002, "{along:?}");
    assert_eq!(
        world.move_and_slide(player, shape, -Vec2::X).unwrap(),
        -Vec2::X
    );
}

#[test]
fn held_diagonal_input_keeps_sliding_after_reaching_a_wall() {
    let mut world = new_world();
    let player = world
        .insert_body(BodyDesc2d {
            kind: BodyKind::Kinematic,
            position: Vec2::new(0.0, -0.2),
            rotation: std::f32::consts::FRAC_PI_4,
            ..Default::default()
        })
        .unwrap();
    let shape = world
        .insert_shape(player, BALL, CollisionLayers::ALL)
        .unwrap();
    let wall = body(&mut world, BodyKind::Static, Vec2::X);
    world
        .insert_shape(
            wall,
            Shape2d::Box {
                half_extents: Vec2::new(0.25, 1.5),
            },
            CollisionLayers::ALL,
        )
        .unwrap();

    let step = 4.0 * world.fixed_dt();
    for _ in 0..15 {
        world.move_and_slide(player, shape, Vec2::X * step).unwrap();
        world.step();
    }
    let diagonal = Vec2::ONE.clamp_length_max(1.0) * step;
    for tick in 0..33 {
        let delta = world.move_and_slide(player, shape, diagonal).unwrap();
        assert!(
            (delta.y - diagonal.y).abs() < 0.002,
            "tick {tick}: {delta:?}"
        );
        assert!(world.body_state(player).unwrap().position.x < 0.5);
        world.step();
    }
}

#[test]
fn sweep_stops_inside_a_corner_without_crossing_either_wall() {
    let mut world = new_world();
    let (player, shape) = mover(&mut world, CollisionLayers::ALL);
    let right = body(&mut world, BodyKind::Static, Vec2::X);
    world
        .insert_shape(right, WALL, CollisionLayers::ALL)
        .unwrap();
    let top = world
        .insert_body(BodyDesc2d {
            kind: BodyKind::Static,
            position: Vec2::Y,
            rotation: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        })
        .unwrap();
    world.insert_shape(top, WALL, CollisionLayers::ALL).unwrap();
    world.step();

    let delta = world
        .move_and_slide(player, shape, Vec2::new(12.0, 4.0))
        .unwrap();
    assert!((0.622..0.625).contains(&delta.x), "{delta:?}");
    assert!((0.622..0.625).contains(&delta.y), "{delta:?}");
}

#[test]
fn sweep_uses_rotated_offset_and_reflects_pose_edits_before_stepping() {
    let mut world = new_world();
    let rotation = std::f32::consts::FRAC_PI_2;
    let player = world
        .insert_body(BodyDesc2d {
            kind: BodyKind::Kinematic,
            rotation,
            ..Default::default()
        })
        .unwrap();
    let shape = world
        .insert_shape_at(
            player,
            Shape2d::Box {
                half_extents: Vec2::new(0.5, 0.2),
            },
            CollisionLayers::new(1, 2),
            Vec2::new(0.75, 0.0),
            false,
        )
        .unwrap();
    let wall = body(&mut world, BodyKind::Static, Vec2::new(9.0, 0.0));
    let wall_shape = world
        .insert_shape(wall, WALL, CollisionLayers::new(2, 1))
        .unwrap();
    world.step();
    world.set_body_pose(wall, Vec2::new(3.0, 0.0), 0.0).unwrap();

    let delta = world.move_and_slide(player, shape, Vec2::X * 7.0).unwrap();
    assert!((2.673..2.675).contains(&delta.x), "{delta:?}");
    assert_eq!(world.body_state(player).unwrap().position, delta);
    assert!((world.body_state(player).unwrap().rotation - rotation).abs() < 1.0e-6);

    let ray = world
        .raycast(Vec2::new(0.0, 1.0), Vec2::X, 3.0, 1)
        .unwrap()
        .unwrap();
    assert_eq!(ray.shape, shape);
    assert!((ray.position.x - (delta.x - 0.2)).abs() < 1.0e-5);

    world.remove_shape(wall_shape).unwrap();
    let delta = world.move_and_slide(player, shape, Vec2::X * 2.0).unwrap();
    assert!((delta.x - 2.0).abs() < 1.0e-6);
}

#[test]
fn sensors_and_reciprocal_masks_filter_the_sweep_and_sensor_events() {
    let mut world = new_world();
    let player_layers = CollisionLayers::new(1, 2);
    let (player, shape) = mover(&mut world, player_layers);
    for (x, layers) in [
        (2.0, CollisionLayers::new(2, 4)),
        (4.0, CollisionLayers::new(4, 1)),
        (8.0, CollisionLayers::new(2, 1)),
    ] {
        let wall = body(&mut world, BodyKind::Static, Vec2::new(x, 0.0));
        world.insert_shape(wall, WALL, layers).unwrap();
    }
    let sensor = body(&mut world, BodyKind::Static, Vec2::new(5.0, 0.0));
    let sensor_shape = world
        .insert_shape_at(sensor, BALL, CollisionLayers::new(2, 1), Vec2::X, true)
        .unwrap();

    let delta = world.move_and_slide(player, shape, Vec2::X * 6.0).unwrap();
    assert_eq!(delta, Vec2::X * 6.0);
    world.step();
    let events = world.drain_contact_events().collect::<Vec<_>>();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].kind, ContactKind::Started);
    assert_eq!(events[0].shapes, [shape, sensor_shape]);

    world
        .set_shape_layers(shape, CollisionLayers::new(1, 0))
        .unwrap();
    world.step();
    let events = world.drain_contact_events().collect::<Vec<_>>();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].kind, ContactKind::Stopped);
    world.set_shape_layers(shape, player_layers).unwrap();

    let delta = world.move_and_slide(player, shape, Vec2::X * 6.0).unwrap();
    assert!((1.622..1.625).contains(&delta.x), "{delta:?}");
    world.step();
    assert_eq!(world.drain_contact_events().count(), 0);
}

#[test]
fn invalid_motion_and_starting_overlap_do_not_change_the_body() {
    let mut world = new_world();
    let (player, shape) = mover(&mut world, CollisionLayers::ALL);
    let wall = body(&mut world, BodyKind::Static, Vec2::ZERO);
    let wall_shape = world
        .insert_shape(wall, WALL, CollisionLayers::ALL)
        .unwrap();
    let sensor_shape = world
        .insert_shape_at(player, BALL, CollisionLayers::ALL, Vec2::ZERO, true)
        .unwrap();
    let mut other = new_world();
    let (foreign_body, foreign_shape) = mover(&mut other, CollisionLayers::ALL);

    for (body, shape, delta, expected) in [
        (player, shape, Vec2::X, PhysicsError::MotionOverlap),
        (player, shape, Vec2::ZERO, PhysicsError::MotionOverlap),
        (
            player,
            shape,
            Vec2::splat(f32::MAX),
            PhysicsError::InvalidMotorIntent,
        ),
        (
            wall,
            wall_shape,
            Vec2::X,
            PhysicsError::NonKinematicBody(wall),
        ),
        (
            player,
            wall_shape,
            Vec2::X,
            PhysicsError::InvalidMotorShape(wall_shape),
        ),
        (
            player,
            sensor_shape,
            Vec2::X,
            PhysicsError::InvalidMotorShape(sensor_shape),
        ),
        (
            foreign_body,
            shape,
            Vec2::X,
            PhysicsError::ForeignBody(foreign_body),
        ),
        (
            player,
            foreign_shape,
            Vec2::X,
            PhysicsError::ForeignShape(foreign_shape),
        ),
    ] {
        assert_eq!(world.move_and_slide(body, shape, delta), Err(expected));
    }
    assert_eq!(world.body_state(player).unwrap().position, Vec2::ZERO);
    world.remove_shape(wall_shape).unwrap();
    assert_eq!(
        world.move_and_slide(player, wall_shape, Vec2::X),
        Err(PhysicsError::StaleShape(wall_shape))
    );
    assert_eq!(
        world.move_and_slide(player, shape, Vec2::X).unwrap(),
        Vec2::X
    );
    world.remove_body(player).unwrap();
    assert_eq!(
        world.move_and_slide(player, shape, Vec2::X),
        Err(PhysicsError::StaleBody(player))
    );
}
