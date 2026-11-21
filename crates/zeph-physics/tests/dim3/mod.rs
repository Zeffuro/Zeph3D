use glam::{Quat, Vec3 as Vector};
use zeph_physics::{
    BodyDesc3d as BodyDesc, BodyKind, BodyState3d as BodyState, CollisionLayers, PhysicsError,
    PhysicsWorld3d as World, Shape3d as Shape,
};

fn xy(x: f32, y: f32) -> Vector {
    Vector::new(x, y, 0.0)
}

fn quarter_turn() -> Quat {
    Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)
}

#[path = "../shared/cases.rs"]
mod cases;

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
