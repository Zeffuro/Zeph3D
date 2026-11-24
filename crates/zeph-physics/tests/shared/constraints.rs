use super::{BodyDesc, FixedDesc, Frame, Shape, SliderDesc, Vector, World, quarter_turn};
use zeph_physics::{BodyKind, CollisionLayers, PhysicsError};

#[test]
fn slider_projects_motion_to_rotated_axis_and_honors_both_limits() {
    let mut world = World::new(Vector::ZERO, 1.0 / 60.0).unwrap();
    let rail = world
        .insert_body(BodyDesc {
            kind: BodyKind::Static,
            ..Default::default()
        })
        .unwrap();
    let carriage = world
        .insert_body(BodyDesc {
            linear_velocity: Vector::X + Vector::Y * 3.0,
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape(carriage, Shape::Ball { radius: 0.25 }, CollisionLayers::ALL)
        .unwrap();
    let frame = Frame {
        anchor: Vector::ZERO,
        orientation: quarter_turn(),
    };
    let slider = SliderDesc {
        local_frames: [frame; 2],
        limits: Some([-0.75, 1.0]),
        contacts_enabled: false,
    };
    let invalid = SliderDesc {
        limits: Some([1.0, -0.75]),
        ..slider
    };
    assert_eq!(
        world.insert_slider([rail, carriage], invalid),
        Err(PhysicsError::InvalidJoint)
    );
    let handle = world.insert_slider([rail, carriage], slider).unwrap();
    for (limit, next_velocity) in [(1.0, -3.0), (-0.75, 3.0)] {
        for _ in 0..120 {
            world.step();
        }
        let state = world.body_state(carriage).unwrap();
        assert!(
            state.position.abs_diff_eq(Vector::Y * limit, 0.015),
            "{state:?}"
        );
        world
            .set_body_linear_velocity(carriage, Vector::X + Vector::Y * next_velocity)
            .unwrap();
    }
    world.remove_body(rail).unwrap();
    assert_eq!(
        world.remove_joint(handle),
        Err(PhysicsError::StaleJoint(handle))
    );
    for _ in 0..30 {
        world.step();
    }
    assert!(world.body_state(carriage).unwrap().position.x > 0.4);
}

#[test]
fn fixed_joint_carries_payload_with_a_moving_body_until_detached() {
    let mut world = World::new(-Vector::Y * 9.81, 1.0 / 60.0).unwrap();
    let carrier = world
        .insert_body(BodyDesc {
            kind: BodyKind::Kinematic,
            linear_velocity: Vector::X,
            ..Default::default()
        })
        .unwrap();
    let payload = world
        .insert_body(BodyDesc {
            position: Vector::Y,
            ..Default::default()
        })
        .unwrap();
    world
        .insert_shape(payload, Shape::Ball { radius: 0.25 }, CollisionLayers::ALL)
        .unwrap();
    let rotation = BodyDesc::default().rotation;
    let local_frames = [0.5, -0.5].map(|offset| Frame {
        anchor: Vector::Y * offset,
        orientation: rotation,
    });
    let desc = FixedDesc {
        local_frames,
        contacts_enabled: false,
    };
    assert_eq!(
        world.insert_fixed([payload; 2], desc),
        Err(PhysicsError::InvalidJoint)
    );
    let handle = world.insert_fixed([carrier, payload], desc).unwrap();
    for _ in 0..120 {
        world.step();
    }
    let a = world.body_state(carrier).unwrap();
    let b = world.body_state(payload).unwrap();
    assert!(a.position.x > 1.9);
    assert!(
        (b.position - a.position).abs_diff_eq(Vector::Y, 0.015),
        "{a:?} {b:?}"
    );
    world.remove_joint(handle).unwrap();
    for _ in 0..30 {
        world.step();
    }
    assert!(world.body_state(payload).unwrap().position.y < 0.0);
}
