use super::{BodyDesc, BodyState, Shape, Vector, World, quarter_turn, xy};
use zeph_physics::{
    BodyHandle, BodyKind, CollisionLayers, ContactKind, PhysicsError, RayFilter, ShapeHandle,
};

const STEP: f32 = 1.0 / 60.0;
const FLOOR: u32 = 1;
const BALL: u32 = 2;

#[test]
fn capsule_ray_extents_follow_the_local_axis_after_rotation() {
    let mut world = World::new(Vector::ZERO, STEP).unwrap();
    let (body, shape) = spawn(
        &mut world,
        BodyKind::Static,
        Vector::ZERO,
        Shape::Capsule {
            half_height: 0.75,
            radius: 0.25,
        },
        CollisionLayers::new(BALL, 0),
    );
    for (half_height, radius) in [(0.0, 0.25), (0.75, f32::NAN), (f32::MAX, f32::MAX)] {
        assert_eq!(
            world.insert_shape(
                body,
                Shape::Capsule {
                    half_height,
                    radius
                },
                CollisionLayers::ALL
            ),
            Err(PhysicsError::InvalidShape),
        );
    }
    for (from, support) in [(Vector::Y, 1.0), (Vector::X, 0.25)] {
        let hit = world
            .raycast(from * 2.0, -from, 3.0, BALL)
            .unwrap()
            .unwrap();
        assert_eq!((hit.body, hit.shape), (body, shape));
        assert!(hit.position.abs_diff_eq(from * support, 1e-5));
        assert!(hit.normal.abs_diff_eq(from, 1e-5));
    }
    world
        .set_body_pose(body, Vector::ZERO, quarter_turn())
        .unwrap();
    for (from, support) in [(Vector::Y, 0.25), (Vector::X, 1.0)] {
        let hit = world
            .raycast(from * 2.0, -from, 3.0, BALL)
            .unwrap()
            .unwrap();
        assert!(hit.position.abs_diff_eq(from * support, 1e-5));
        assert!(hit.normal.abs_diff_eq(from, 1e-5));
    }
}

fn spawn(
    world: &mut World,
    kind: BodyKind,
    position: Vector,
    shape: Shape,
    layers: CollisionLayers,
) -> (BodyHandle, ShapeHandle) {
    let body = world
        .insert_body(BodyDesc {
            kind,
            position,
            ..BodyDesc::default()
        })
        .unwrap();
    (body, world.insert_shape(body, shape, layers).unwrap())
}

fn fall() -> Vec<(BodyState, Vec<ContactKind>)> {
    let mut world = World::new(xy(0.0, -9.81), STEP).unwrap();
    let (floor, floor_shape) = spawn(
        &mut world,
        BodyKind::Static,
        xy(0.0, -0.5),
        Shape::Box {
            half_extents: Vector::splat(1.0) + xy(4.0, -0.5),
        },
        CollisionLayers::new(FLOOR, BALL),
    );
    let (ball, ball_shape) = spawn(
        &mut world,
        BodyKind::Dynamic,
        xy(0.0, 4.0),
        Shape::Ball { radius: 0.5 },
        CollisionLayers::new(BALL, FLOOR),
    );
    let mut snapshots = Vec::new();
    for _ in 0..180 {
        world.step();
        let events: Vec<_> = world
            .drain_contact_events()
            .map(|event| {
                assert_eq!(event.bodies, [floor, ball]);
                assert_eq!(event.shapes, [floor_shape, ball_shape]);
                event.kind
            })
            .collect();
        snapshots.push((world.body_state(ball).unwrap(), events));
    }
    assert!(snapshots[0].0.linear_velocity.y < 0.0);
    let resting = world.body_state(ball).unwrap();
    assert!((resting.position.y - 0.5).abs() < 0.02, "{resting:?}");
    assert!(resting.linear_velocity.length() < 0.01);
    assert!(
        snapshots
            .iter()
            .any(|(_, events)| events.contains(&ContactKind::Started))
    );

    world
        .set_body_pose(ball, xy(0.0, 4.0), quarter_turn())
        .unwrap();
    world.step();
    let stopped: Vec<_> = world.drain_contact_events().collect();
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0].kind, ContactKind::Stopped);
    assert_eq!(stopped[0].shapes, [floor_shape, ball_shape]);
    snapshots
}

#[test]
fn fixed_step_falls_and_repeats_contacts() {
    assert_eq!(fall(), fall());
}

#[test]
fn layers_require_mutual_match_and_can_change_during_contact() {
    let mut world = World::new(Vector::ZERO, STEP).unwrap();
    let (_, floor) = spawn(
        &mut world,
        BodyKind::Static,
        Vector::ZERO,
        Shape::Box {
            half_extents: Vector::splat(1.0),
        },
        CollisionLayers::new(FLOOR, BALL),
    );
    let (body, ball) = spawn(
        &mut world,
        BodyKind::Dynamic,
        xy(1.25, 0.0),
        Shape::Ball { radius: 0.5 },
        CollisionLayers::new(BALL, BALL),
    );
    world.step();
    assert_eq!(world.drain_contact_events().count(), 0);
    assert_eq!(world.body_state(body).unwrap().position, xy(1.25, 0.0));

    world
        .set_shape_layers(ball, CollisionLayers::new(BALL, FLOOR))
        .unwrap();
    world.step();
    let events: Vec<_> = world.drain_contact_events().collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, ContactKind::Started);
    assert_eq!(events[0].shapes, [floor, ball]);

    world
        .set_shape_layers(floor, CollisionLayers::new(FLOOR, 0))
        .unwrap();
    world.step();
    let events: Vec<_> = world.drain_contact_events().collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, ContactKind::Stopped);
    assert_eq!(events[0].shapes, [floor, ball]);
}

#[test]
fn raycast_reports_live_world_units_before_and_after_steps() {
    let mut world = World::new(Vector::ZERO, STEP).unwrap();
    let (near_body, near) = spawn(
        &mut world,
        BodyKind::Static,
        xy(2.0, 0.0),
        Shape::Ball { radius: 0.5 },
        CollisionLayers::new(FLOOR, 0),
    );
    let (far_body, far) = spawn(
        &mut world,
        BodyKind::Static,
        xy(5.0, 0.0),
        Shape::Box {
            half_extents: Vector::splat(0.5) + xy(0.5, 0.0),
        },
        CollisionLayers::new(BALL, 0),
    );
    for _ in 0..2 {
        let hit = world
            .raycast(Vector::ZERO, Vector::X * f32::MAX, 10.0, u32::MAX)
            .unwrap()
            .unwrap();
        assert_eq!((hit.body, hit.shape), (near_body, near));
        assert!((hit.distance - 1.5).abs() < 1e-6);
        assert_eq!(hit.normal, -Vector::X);
        let hit = world
            .raycast(Vector::ZERO, Vector::X * 1e-35, 10.0, BALL)
            .unwrap()
            .unwrap();
        assert_eq!((hit.body, hit.shape), (far_body, far));
        assert_eq!(hit.position, xy(4.0, 0.0));
        assert!(
            world
                .raycast(Vector::ZERO, Vector::X * 4.0, 3.9, BALL)
                .unwrap()
                .is_none()
        );
        world.step();
    }

    world
        .set_body_pose(far_body, xy(9.0, 0.0), quarter_turn())
        .unwrap();
    for _ in 0..2 {
        let hit = world
            .raycast(Vector::ZERO, Vector::X, 10.0, BALL)
            .unwrap()
            .unwrap();
        assert_eq!(hit.shape, far);
        assert!((hit.distance - 8.5).abs() < 1e-5);
        world.step();
    }
    world
        .set_shape_layers(far, CollisionLayers::new(FLOOR, 0))
        .unwrap();
    assert!(
        world
            .raycast(Vector::ZERO, Vector::X, 10.0, BALL)
            .unwrap()
            .is_none()
    );
    world.remove_body(near_body).unwrap();
    assert_eq!(
        world
            .raycast(Vector::ZERO, Vector::X, 10.0, FLOOR)
            .unwrap()
            .unwrap()
            .shape,
        far
    );
    assert_eq!(
        world
            .raycast(xy(9.0, 0.0), Vector::X, 1.0, FLOOR)
            .unwrap()
            .unwrap()
            .distance,
        0.0
    );
}

#[test]
fn filtered_ray_respects_body_exclusion_sensors_and_layers_on_both_query_paths() {
    let mut world = World::new(Vector::ZERO, STEP).unwrap();
    let (own, _) = spawn(
        &mut world,
        BodyKind::Static,
        Vector::ZERO,
        Shape::Ball { radius: 0.5 },
        CollisionLayers::new(FLOOR, 0),
    );
    let sensor = world
        .insert_body(BodyDesc {
            kind: BodyKind::Static,
            position: xy(2.0, 0.0),
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape_with_sensor(
            sensor,
            Shape::Ball { radius: 0.5 },
            CollisionLayers::new(FLOOR, 0),
            true,
        )
        .unwrap();
    let (solid, _) = spawn(
        &mut world,
        BodyKind::Static,
        xy(4.0, 0.0),
        Shape::Ball { radius: 0.5 },
        CollisionLayers::new(BALL, 0),
    );
    let filter = RayFilter {
        exclude_body: Some(own),
        ..RayFilter::default()
    };
    for _ in 0..2 {
        let cast = |filter| world.raycast_filtered(Vector::ZERO, Vector::X, 8.0, filter);
        assert_eq!(cast(filter).unwrap().unwrap().body, sensor);
        assert_eq!(
            cast(RayFilter {
                include_sensors: false,
                ..filter
            })
            .unwrap()
            .unwrap()
            .body,
            solid
        );
        assert!(
            cast(RayFilter {
                include_sensors: false,
                mask: FLOOR,
                ..filter
            })
            .unwrap()
            .is_none()
        );
        world.step();
    }
    world.remove_body(own).unwrap();
    assert_eq!(
        world.raycast_filtered(Vector::ZERO, Vector::X, 8.0, filter),
        Err(PhysicsError::StaleBody(own))
    );
}

#[test]
fn removal_stops_contacts_once_and_never_resurrects_handles() {
    let mut world = World::new(Vector::ZERO, STEP).unwrap();
    let mut other = World::new(Vector::ZERO, STEP).unwrap();
    let shape_desc = Shape::Ball { radius: 1.0 };
    let (anchor, anchor_shape) = spawn(
        &mut world,
        BodyKind::Static,
        Vector::ZERO,
        shape_desc,
        CollisionLayers::ALL,
    );
    let (body, shape) = spawn(
        &mut world,
        BodyKind::Dynamic,
        Vector::X,
        shape_desc,
        CollisionLayers::ALL,
    );
    let (foreign_body, foreign_shape) = spawn(
        &mut other,
        BodyKind::Dynamic,
        Vector::X,
        shape_desc,
        CollisionLayers::ALL,
    );
    assert_eq!(
        world.remove_body(foreign_body),
        Err(PhysicsError::ForeignBody(foreign_body))
    );
    assert_eq!(
        world.remove_shape(foreign_shape),
        Err(PhysicsError::ForeignShape(foreign_shape))
    );
    assert_eq!(world.body_state(foreign_body), None);
    assert_eq!(world.shape_body(foreign_shape), None);

    world.step();
    let started: Vec<_> = world.drain_contact_events().collect();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].kind, ContactKind::Started);
    assert_eq!(started[0].shapes, [anchor_shape, shape]);
    world.remove_shape(shape).unwrap();
    let stopped: Vec<_> = world.drain_contact_events().collect();
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0].kind, ContactKind::Stopped);
    assert_eq!(stopped[0].bodies, [anchor, body]);
    let new_shape = world
        .insert_shape(body, shape_desc, CollisionLayers::ALL)
        .unwrap();
    assert_ne!(shape, new_shape);
    assert_eq!(
        world.remove_shape(shape),
        Err(PhysicsError::StaleShape(shape))
    );
    assert_eq!(world.shape_body(new_shape), Some(body));
    world.step();
    let events: Vec<_> = world.drain_contact_events().collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, ContactKind::Started);
    assert_eq!(events[0].shapes, [anchor_shape, new_shape]);

    world.remove_body(body).unwrap();
    assert_eq!(
        world.insert_shape(body, shape_desc, CollisionLayers::ALL),
        Err(PhysicsError::StaleBody(body))
    );
    assert_eq!(
        world.remove_shape(new_shape),
        Err(PhysicsError::StaleShape(new_shape))
    );
    let replacement = world.insert_body(BodyDesc::default()).unwrap();
    assert_ne!(body, replacement);
    assert_eq!(world.body_state(body), None);
    world.step();
    let events: Vec<_> = world.drain_contact_events().collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, ContactKind::Stopped);
    assert_eq!(events[0].shapes, [anchor_shape, new_shape]);
}

#[test]
fn validates_inputs_and_advances_kinematics_by_fixed_dt() {
    assert!(matches!(
        World::new(Vector::ZERO, 0.0),
        Err(PhysicsError::InvalidStep)
    ));
    assert!(matches!(
        World::new(Vector::splat(f32::NAN), STEP),
        Err(PhysicsError::InvalidGravity)
    ));
    let mut world = World::new(Vector::ZERO, STEP).unwrap();
    assert_eq!(world.fixed_dt(), STEP);
    let body = world
        .insert_body(BodyDesc {
            kind: BodyKind::Kinematic,
            ..BodyDesc::default()
        })
        .unwrap();
    assert_eq!(
        world.insert_shape(body, Shape::Ball { radius: -1.0 }, CollisionLayers::ALL),
        Err(PhysicsError::InvalidShape)
    );
    assert_eq!(
        world.set_body_linear_velocity(body, Vector::splat(f32::INFINITY)),
        Err(PhysicsError::InvalidVelocity)
    );
    assert_eq!(
        world.raycast(Vector::ZERO, Vector::ZERO, 100.0, u32::MAX),
        Err(PhysicsError::InvalidRay)
    );
    let shape = world
        .insert_shape(body, Shape::Ball { radius: 0.5 }, CollisionLayers::ALL)
        .unwrap();
    let origin = xy(5.0, 2.0);
    assert!(
        world
            .raycast(origin, -Vector::Y, 5.0, u32::MAX)
            .unwrap()
            .is_none()
    );
    world
        .set_body_linear_velocity(body, Vector::X * 300.0)
        .unwrap();
    world.step();
    let state = world.body_state(body).unwrap();
    assert!(state.position.abs_diff_eq(Vector::X * 300.0 * STEP, 1e-6));
    assert_eq!(state.linear_velocity, Vector::X * 300.0);
    let hit = world
        .raycast(origin, -Vector::Y, 5.0, u32::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(hit.shape, shape);
    assert!((hit.distance - 1.5).abs() < 1e-6);
}
