use glam::{Quat, Vec3};
use zeph_physics::{
    BodyDesc3d, BodyKind, CharacterMotor3d, CollisionLayers, MotorConfig3d, MotorIntent3d,
    PhysicsError, PhysicsWorld3d, Shape3d,
};

const TERRAIN: u32 = 1 << 2;
const OTHER: u32 = 1 << 3;
const DT: f32 = 1.0 / 60.0;

fn patch() -> (Vec<Vec3>, Vec<[u32; 3]>) {
    (
        vec![Vec3::ZERO, Vec3::X * 2.0, Vec3::Z * 2.0, Vec3::splat(2.0)],
        vec![[0, 2, 1], [1, 2, 3]],
    )
}

#[test]
fn queries_exact_triangles_and_their_owner_amid_overlapping_shapes() {
    let mut world = PhysicsWorld3d::new(Vec3::ZERO, DT).unwrap();
    let position = Vec3::new(8.0, 3.0, -5.0);
    let rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let body = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            position,
            rotation,
            ..BodyDesc3d::default()
        })
        .unwrap();
    let (vertices, triangles) = patch();
    let mesh = world
        .insert_static_trimesh(body, vertices, triangles, CollisionLayers::new(TERRAIN, 0))
        .unwrap();
    let other = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            position: position + rotation * Vec3::new(1.0, 4.0, 1.0),
            ..BodyDesc3d::default()
        })
        .unwrap();
    world
        .insert_shape(
            other,
            Shape3d::Ball { radius: 2.0 },
            CollisionLayers::new(OTHER, u32::MAX),
        )
        .unwrap();

    let check_queries = |world: &PhysicsWorld3d| {
        assert_eq!(world.shape_body(mesh), Some(body));
        for (x, z, height) in [(0.5, 0.5, 0.0), (1.0, 1.0, 0.0), (1.5, 1.5, 1.0)] {
            let origin = position + rotation * Vec3::new(x, 8.0, z);
            let hit = world
                .raycast(origin, Vec3::NEG_Y, 12.0, TERRAIN)
                .unwrap()
                .unwrap();
            assert_eq!((hit.body, hit.shape), (body, mesh));
            assert!(
                (hit.position.y - position.y - height).abs() < 1e-5,
                "{hit:?}"
            );
            assert!((hit.distance - (8.0 - height)).abs() < 1e-5, "{hit:?}");
            assert!(hit.normal.y > 0.5, "{hit:?}");
            assert_eq!(
                world
                    .raycast(origin, Vec3::NEG_Y, 12.0, TERRAIN | OTHER)
                    .unwrap()
                    .unwrap()
                    .body,
                other
            );
        }

        let origin = position + rotation * Vec3::new(0.5, 8.0, 0.5);
        let sweep = world
            .sphere_cast(origin, Vec3::NEG_Y, 12.0, 0.25, TERRAIN)
            .unwrap()
            .unwrap();
        assert_eq!((sweep.body, sweep.shape), (body, mesh));
        assert!(
            (sweep.position.y - position.y - 0.25).abs() < 1e-4,
            "{sweep:?}"
        );
        let outside = position + rotation * Vec3::new(2.01, 8.0, 1.5);
        assert!(
            world
                .raycast(outside, Vec3::NEG_Y, 12.0, TERRAIN)
                .unwrap()
                .is_none()
        );
    };
    check_queries(&world);
    world.step();
    check_queries(&world);
    world.remove_body(body).unwrap();
    assert_eq!(world.shape_body(mesh), None);
    assert_eq!(
        world.remove_shape(mesh),
        Err(PhysicsError::StaleShape(mesh))
    );
}

#[test]
fn capsule_walks_across_welded_triangle_and_grid_seams() {
    let mut world = PhysicsWorld3d::new(Vec3::ZERO, DT).unwrap();
    let body = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            ..BodyDesc3d::default()
        })
        .unwrap();
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for z in 0..8 {
        for x in 0..8 {
            let base = vertices.len() as u32;
            let corner = Vec3::new(x as f32, 0.0, z as f32);
            vertices.extend([
                corner,
                corner + Vec3::X,
                corner + Vec3::Z,
                corner + Vec3::X + Vec3::Z,
            ]);
            triangles.extend([[base, base + 2, base + 1], [base + 1, base + 2, base + 3]]);
        }
    }
    world
        .insert_static_trimesh(body, vertices, triangles, CollisionLayers::ALL)
        .unwrap();
    let config = MotorConfig3d {
        step_height: 0.0,
        ..MotorConfig3d::default()
    };
    for (start, movement) in [
        (Vec3::new(0.5, 0.0, 1.37), Vec3::X),
        (Vec3::new(0.5, 0.0, 0.5), Vec3::new(1.0, 0.0, 1.0)),
    ] {
        let start = start.with_y(config.skin);
        let mut motor = CharacterMotor3d::new(config, start).unwrap();
        assert_eq!(motor.respawn(&world, start).unwrap().ground, Some(body));
        for tick in 1..=72 {
            world.step();
            let state = motor
                .step(
                    &world,
                    MotorIntent3d {
                        movement,
                        jump: false,
                    },
                )
                .unwrap();
            let expected = start + movement.normalize() * (config.speed * DT * tick as f32);
            assert_eq!(state.ground, Some(body), "tick {tick}: {state:?}");
            assert!(state.ground_normal.y > 0.999, "tick {tick}: {state:?}");
            assert!(
                state.feet.with_y(config.skin).abs_diff_eq(expected, 0.01)
                    && (state.feet.y - config.skin).abs() < 0.002,
                "tick {tick}: {state:?}, expected {expected}"
            );
        }
    }
}

#[test]
fn capsule_stays_grounded_while_crossing_a_triangulated_ridge() {
    let mut world = PhysicsWorld3d::new(Vec3::ZERO, DT).unwrap();
    let body = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            ..BodyDesc3d::default()
        })
        .unwrap();
    let height = |x: f32| (4.0 - (x - 4.0).abs()) * 0.25;
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for z in -2..=2 {
        for x in 0..=8 {
            vertices.push(Vec3::new(x as f32, height(x as f32), z as f32));
        }
    }
    for z in 0..4 {
        for x in 0..8 {
            let a = z * 9 + x;
            triangles.extend([[a, a + 9, a + 1], [a + 1, a + 9, a + 10]]);
        }
    }
    world
        .insert_static_trimesh(body, vertices, triangles, CollisionLayers::ALL)
        .unwrap();

    let config = MotorConfig3d {
        step_height: 0.0,
        ..MotorConfig3d::default()
    };
    let clearance = (config.radius + config.skin) * 1.0625_f32.sqrt() - config.radius;
    let start = Vec3::new(0.5, height(0.5) + clearance, 0.19);
    let mut motor = CharacterMotor3d::new(config, start).unwrap();
    assert_eq!(motor.respawn(&world, start).unwrap().ground, Some(body));
    for tick in 1..=84 {
        world.step();
        let state = motor
            .step(
                &world,
                MotorIntent3d {
                    movement: Vec3::X,
                    jump: false,
                },
            )
            .unwrap();
        let difference = state.feet.y - height(state.feet.x);
        assert_eq!(state.ground, Some(body), "tick {tick}: {state:?}");
        assert!(
            (0.013..0.07).contains(&difference),
            "tick {tick}: {state:?}"
        );
        assert!(
            (state.feet.z - start.z).abs() < 0.01,
            "tick {tick}: {state:?}"
        );
    }
    assert!(motor.state().feet.x > 6.3, "{:?}", motor.state());
}

#[test]
fn rejects_invalid_triangle_data_and_nonstatic_or_invalid_body_handles() {
    let mut world = PhysicsWorld3d::new(Vec3::ZERO, DT).unwrap();
    let fixed = BodyDesc3d {
        kind: BodyKind::Static,
        ..BodyDesc3d::default()
    };
    let body = world.insert_body(fixed).unwrap();
    let insert = |world: &mut PhysicsWorld3d, body, vertices, triangles| {
        world.insert_static_trimesh(body, vertices, triangles, CollisionLayers::ALL)
    };
    let (vertices, triangles) = patch();
    for (bad_vertices, bad_triangles) in [
        (Vec::new(), triangles.clone()),
        (vertices.clone(), Vec::new()),
        (vertices.clone(), vec![[0, 2, u32::MAX]]),
        (vertices.clone(), vec![[0, 0, 1]]),
        (vec![Vec3::NAN, Vec3::X, Vec3::Z], vec![[0, 1, 2]]),
        (vec![Vec3::ZERO, Vec3::X, Vec3::Z * 1.0e7], vec![[0, 1, 2]]),
        (vec![Vec3::ZERO, Vec3::X, Vec3::X * 2.0], vec![[0, 1, 2]]),
        (vec![Vec3::ZERO; 262_145], triangles.clone()),
        (vertices.clone(), vec![[0, 2, 1]; 524_289]),
    ] {
        assert_eq!(
            insert(&mut world, body, bad_vertices, bad_triangles),
            Err(PhysicsError::InvalidTriangleMesh)
        );
    }

    for kind in [BodyKind::Dynamic, BodyKind::Kinematic] {
        let moving = world.insert_body(BodyDesc3d { kind, ..fixed }).unwrap();
        assert_eq!(
            insert(&mut world, moving, vertices.clone(), triangles.clone()),
            Err(PhysicsError::NonStaticMeshBody(moving))
        );
    }
    assert!(
        world
            .raycast(Vec3::new(0.5, 3.0, 0.5), Vec3::NEG_Y, 4.0, u32::MAX)
            .unwrap()
            .is_none()
    );

    let mut other_world = PhysicsWorld3d::new(Vec3::ZERO, DT).unwrap();
    let foreign = other_world.insert_body(fixed).unwrap();
    assert_eq!(
        insert(&mut world, foreign, vertices.clone(), triangles.clone()),
        Err(PhysicsError::ForeignBody(foreign))
    );
    world.remove_body(body).unwrap();
    let replacement = world.insert_body(fixed).unwrap();
    assert_eq!(
        insert(&mut world, body, vertices.clone(), triangles.clone()),
        Err(PhysicsError::StaleBody(body))
    );
    let mesh = insert(&mut world, replacement, vertices, triangles).unwrap();
    assert_eq!(world.shape_body(mesh), Some(replacement));
}
