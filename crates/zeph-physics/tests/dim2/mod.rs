use glam::Vec2 as Vector;
use zeph_physics::{
    BodyDesc2d as BodyDesc, BodyKind, BodyState2d as BodyState, CollisionLayers,
    FixedDesc2d as FixedDesc, HingeDesc2d, JointFrame2d as Frame, PhysicsError,
    PhysicsWorld2d as World, Shape2d as Shape, SliderDesc2d as SliderDesc,
};

fn xy(x: f32, y: f32) -> Vector {
    Vector::new(x, y)
}

fn quarter_turn() -> f32 {
    std::f32::consts::FRAC_PI_2
}

#[path = "../shared/cases.rs"]
mod cases;
#[path = "../shared/constraints.rs"]
mod constraints;
mod motor;

#[test]
fn pin_keeps_local_anchors_together_and_retires_handles_with_bodies() {
    let dt = 1.0 / 60.0;
    let mut world = World::new(xy(0.0, -9.81), dt).unwrap();
    let pivot = world
        .insert_body(BodyDesc {
            kind: BodyKind::Static,
            ..Default::default()
        })
        .unwrap();
    let arm = world
        .insert_body(BodyDesc {
            position: Vector::X,
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape(
            arm,
            Shape::Box {
                half_extents: xy(1.0, 0.12),
            },
            CollisionLayers::ALL,
        )
        .unwrap();
    let spec = HingeDesc2d {
        local_anchors: [Vector::ZERO, -Vector::X],
        contacts_enabled: false,
    };
    assert_eq!(
        world.insert_hinge([arm, arm], spec),
        Err(PhysicsError::InvalidJoint)
    );
    let joint = world.insert_hinge([pivot, arm], spec).unwrap();
    let mut other = World::new(Vector::ZERO, dt).unwrap();
    assert_eq!(
        other.remove_joint(joint),
        Err(PhysicsError::ForeignJoint(joint))
    );
    let mut maximum_turn = 0.0_f32;
    for _ in 0..120 {
        world.step();
        let state = world.body_state(arm).unwrap();
        let anchor = state.position - Vector::from_angle(state.rotation);
        assert!(anchor.length() < 0.03, "{anchor:?}");
        maximum_turn = maximum_turn.max(state.rotation.abs());
    }
    assert!(maximum_turn > 0.5);
    world.remove_joint(joint).unwrap();
    assert_eq!(
        world.remove_joint(joint),
        Err(PhysicsError::StaleJoint(joint))
    );
    let next = world.insert_hinge([pivot, arm], spec).unwrap();
    assert_ne!(joint, next);
    assert_eq!(
        world.remove_joint(joint),
        Err(PhysicsError::StaleJoint(joint))
    );
    world.remove_body(pivot).unwrap();
    assert_eq!(
        world.remove_joint(next),
        Err(PhysicsError::StaleJoint(next))
    );
    let before = world.body_state(arm).unwrap().linear_velocity.y;
    world.step();
    let after = world.body_state(arm).unwrap().linear_velocity.y;
    assert!((after - before + 9.81 * dt).abs() < 1e-4);
}
