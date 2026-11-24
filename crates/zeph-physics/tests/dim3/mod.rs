use glam::{Quat, Vec3 as Vector};
use zeph_physics::{
    BodyDesc3d as BodyDesc, BodyKind, BodyState3d as BodyState, CollisionLayers,
    FixedDesc3d as FixedDesc, HingeDesc3d, JointFrame3d as Frame, PhysicsError,
    PhysicsWorld3d as World, Shape3d as Shape, SliderDesc3d as SliderDesc,
};

fn xy(x: f32, y: f32) -> Vector {
    Vector::new(x, y, 0.0)
}

fn quarter_turn() -> Quat {
    Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)
}

#[path = "../shared/cases.rs"]
mod cases;
#[path = "../shared/constraints.rs"]
mod constraints;
mod motor;
mod trimesh;

#[test]
fn cylinder_supports_a_falling_body_on_a_flat_cap() {
    let mut world = World::new(-Vector::Y * 9.81, 1.0 / 60.0).unwrap();
    let floor = world
        .insert_body(BodyDesc {
            kind: BodyKind::Static,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        world.insert_shape(
            floor,
            Shape::Cylinder {
                half_height: f32::INFINITY,
                radius: 1.0
            },
            CollisionLayers::ALL
        ),
        Err(PhysicsError::InvalidShape),
    );
    world
        .insert_shape(
            floor,
            Shape::Cylinder {
                half_height: 0.25,
                radius: 1.0,
            },
            CollisionLayers::ALL,
        )
        .unwrap();
    let offset = Vector::new(0.7, 0.0, 0.5);
    let top = world
        .raycast(offset + Vector::Y * 2.0, -Vector::Y, 3.0, u32::MAX)
        .unwrap()
        .unwrap();
    assert!(top.position.abs_diff_eq(offset + Vector::Y * 0.25, 1e-5));
    assert!(top.normal.abs_diff_eq(Vector::Y, 1e-5));
    assert!(
        world
            .raycast(offset * 1.25 + Vector::Y * 2.0, -Vector::Y, 3.0, u32::MAX)
            .unwrap()
            .is_none()
    );
    let ball = world
        .insert_body(BodyDesc {
            position: offset + Vector::Y * 1.5,
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape(ball, Shape::Ball { radius: 0.2 }, CollisionLayers::ALL)
        .unwrap();
    for _ in 0..120 {
        world.step();
    }
    let state = world.body_state(ball).unwrap();
    assert!(state.position.abs_diff_eq(offset + Vector::Y * 0.45, 0.015));
}

#[test]
fn hinge_preserves_the_shared_axis_when_local_axes_differ() {
    let mut world = World::new(Vector::ZERO, 1.0 / 60.0).unwrap();
    let pivot = world
        .insert_body(BodyDesc {
            kind: BodyKind::Static,
            rotation: quarter_turn(),
            ..Default::default()
        })
        .unwrap();
    let board = world
        .insert_body(BodyDesc {
            position: Vector::X,
            linear_velocity: Vector::Z,
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape(
            board,
            Shape::Box {
                half_extents: Vector::new(0.95, 0.13, 0.32),
            },
            CollisionLayers::ALL,
        )
        .unwrap();
    let valid = HingeDesc3d {
        local_anchors: [Vector::ZERO, -Vector::X],
        local_axes: [Vector::X * 5.0, Vector::Y * 0.2],
        contacts_enabled: false,
    };
    assert_eq!(
        world.insert_hinge(
            [pivot, board],
            HingeDesc3d {
                local_axes: [Vector::ZERO, Vector::Y],
                ..valid
            }
        ),
        Err(PhysicsError::InvalidJoint)
    );
    let joint = world.insert_hinge([pivot, board], valid).unwrap();
    let mut moved = 0.0_f32;
    for _ in 0..120 {
        world.step();
        let state = world.body_state(board).unwrap();
        assert!((state.position - state.rotation * Vector::X).length() < 0.02);
        assert!((state.rotation * Vector::Y).abs_diff_eq(Vector::Y, 1e-4));
        moved = moved.max(state.position.z.abs());
    }
    assert!(moved > 0.25);
    world.remove_body(board).unwrap();
    assert_eq!(
        world.remove_joint(joint),
        Err(PhysicsError::StaleJoint(joint))
    );
}

#[test]
fn normalizes_input_quaternions_and_queries_on_z() {
    let mut world = World::new(Vector::ZERO, 1.0 / 60.0).unwrap();
    let scaled = Quat::from_xyzw(0.0, 0.0, 2.0, 2.0);
    let body = world
        .insert_body(BodyDesc {
            kind: BodyKind::Static,
            position: Vector::Z * 5.0,
            rotation: scaled,
            ..BodyDesc::default()
        })
        .unwrap();
    let state = world.body_state(body).unwrap();
    assert!(state.rotation.abs_diff_eq(quarter_turn(), 1e-6));
    world
        .insert_shape(body, Shape::Ball { radius: 1.0 }, CollisionLayers::ALL)
        .unwrap();
    let hit = world
        .raycast(Vector::ZERO, Vector::Z, 5.0, u32::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(hit.body, body);
    assert_eq!(hit.distance, 4.0);
    assert!(hit.normal.abs_diff_eq(-Vector::Z, 1e-6));
    assert_eq!(
        world.set_body_pose(body, Vector::ZERO, Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)),
        Err(PhysicsError::InvalidPose),
    );
    assert_eq!(world.body_state(body), Some(state));
}
