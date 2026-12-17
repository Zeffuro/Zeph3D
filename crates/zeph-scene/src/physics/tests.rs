use std::time::Duration;

use glam::{Vec2, Vec3};

use crate::{LocalTransform, Visual};

use super::*;

fn bodies(scene: &mut Runtime) -> Result<[EntityId; 2]> {
    Ok([
        scene.spawn(
            None,
            LocalTransform::default(),
            None,
            Some(Visual::Collider(0)),
        )?,
        scene.spawn(
            None,
            LocalTransform::default(),
            None,
            Some(Visual::Collider(1)),
        )?,
    ])
}

fn world_2d() -> Result<(Runtime, [EntityId; 2])> {
    let mut scene = Runtime::default();
    let entities = bodies(&mut scene)?;
    scene.advance(Duration::ZERO)?;
    let mut world = PhysicsWorld2d::new(Vec2::new(0.0, -9.81), STEP_SECONDS)?;
    let floor = world.insert_body(BodyDesc2d {
        kind: BodyKind::Static,
        position: -Vec2::Y,
        ..Default::default()
    })?;
    let ball = world.insert_body(BodyDesc2d {
        position: 2.0 * Vec2::Y,
        ..Default::default()
    })?;
    world.insert_shape(
        floor,
        Shape2d::Box {
            half_extents: Vec2::new(3.0, 0.2),
        },
        CollisionLayers::ALL,
    )?;
    world.insert_shape(ball, Shape2d::Ball { radius: 0.3 }, CollisionLayers::ALL)?;
    scene.bind_physics_2d(world, entities.into_iter().zip([floor, ball]).collect())?;
    Ok((scene, entities))
}

fn world_3d() -> Result<(Runtime, [EntityId; 2])> {
    let mut scene = Runtime::default();
    let entities = bodies(&mut scene)?;
    let mut world = PhysicsWorld3d::new(Vec3::new(0.0, -9.81, 0.0), STEP_SECONDS)?;
    let floor = world.insert_body(BodyDesc3d {
        kind: BodyKind::Static,
        position: -Vec3::Y,
        ..Default::default()
    })?;
    let ball = world.insert_body(BodyDesc3d {
        position: 2.0 * Vec3::Y,
        ..Default::default()
    })?;
    world.insert_shape(
        floor,
        Shape3d::Box {
            half_extents: Vec3::new(3.0, 0.2, 3.0),
        },
        CollisionLayers::ALL,
    )?;
    world.insert_shape(ball, Shape3d::Ball { radius: 0.3 }, CollisionLayers::ALL)?;
    scene.bind_physics_3d(world, entities.into_iter().zip([floor, ball]).collect())?;
    Ok((scene, entities))
}

fn replay(
    (mut scene, entities): (Runtime, [EntityId; 2]),
    frames: usize,
) -> Result<(Vec<(u64, ContactKind)>, Vec3)> {
    let time = |tick: usize| {
        Duration::from_nanos(((tick as u64) * 1_000_000_000).div_ceil(u64::from(FIXED_HZ)))
    };
    scene.advance(Duration::ZERO)?;
    let start = scene.with_render_world(|world| world.instances()[1].transform.w_axis.truncate());
    assert_eq!(start, Vec3::new(0.0, 2.0, 0.0));
    let mut trace = Vec::new();
    for (begin, end) in (0..180).step_by(frames).zip((frames..=180).step_by(frames)) {
        scene.advance(time(end) - time(begin))?;
        scene.with_physics_contacts(|contacts| {
            for contact in contacts {
                assert!(
                    entities
                        .iter()
                        .all(|entity| contact.entities.contains(entity))
                );
                trace.push((contact.tick, contact.kind));
            }
        });
    }
    let position = scene.with_render_world(|world| {
        assert_eq!(world.tick(), 180);
        world.instances()[1].transform.w_axis.truncate()
    });
    scene.advance(Duration::ZERO)?;
    scene.with_physics_contacts(|contacts| assert!(contacts.is_empty()));
    Ok((trace, position))
}

#[test]
fn both_dimensions_replay_physics_contacts_and_extracted_poses() -> Result<()> {
    for create in [world_2d, world_3d] {
        let direct = replay(create()?, 1)?;
        assert_eq!(direct, replay(create()?, 4)?);
        assert!(
            direct
                .0
                .iter()
                .any(|&(tick, kind)| tick > 5 && kind == ContactKind::Started)
        );
        assert!(
            (-0.54..=-0.46).contains(&direct.1.y),
            "resting position {:?}",
            direct.1
        );
    }
    Ok(())
}

#[test]
fn invalid_bindings_do_not_prevent_a_later_valid_binding() -> Result<()> {
    let mut scene = Runtime::default();
    let [root, sibling] = bodies(&mut scene)?;
    let child = scene.spawn(Some(root), LocalTransform::default(), None, None)?;
    let incorrect = PhysicsWorld2d::new(Vec2::ZERO, STEP_SECONDS * 2.0)?;
    assert!(scene.bind_physics_2d(incorrect, vec![]).is_err());
    let mut world = PhysicsWorld2d::new(Vec2::ZERO, STEP_SECONDS)?;
    let body = world.insert_body(BodyDesc2d::default())?;
    assert!(scene.bind_physics_2d(world, vec![(child, body)]).is_err());
    let mut world = PhysicsWorld2d::new(Vec2::ZERO, STEP_SECONDS)?;
    let body = world.insert_body(BodyDesc2d::default())?;
    assert!(
        scene
            .bind_physics_2d(world, vec![(root, body), (sibling, body)])
            .is_err()
    );
    let mut world = PhysicsWorld2d::new(Vec2::ZERO, STEP_SECONDS)?;
    let body = world.insert_body(BodyDesc2d::default())?;
    scene.bind_physics_2d(world, vec![(root, body)])?;
    scene.advance(Duration::from_millis(17))?;
    Ok(())
}

#[test]
fn offline_sampling_uses_the_current_pose_at_the_first_boundary() -> Result<()> {
    let first = Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(FIXED_HZ)));
    let body_y =
        |scene: &Runtime| scene.with_render_world(|world| world.instances()[1].transform.w_axis.y);
    for create in [world_2d, world_3d] {
        let (mut current, _) = create()?;
        let (mut interpolated, _) = create()?;
        current.advance_current_pose(first)?;
        interpolated.advance(first)?;
        assert_eq!(body_y(&interpolated), 2.0);
        assert!(body_y(&current) < 2.0);
        current.advance(Duration::ZERO)?;
        assert_eq!(body_y(&current), body_y(&interpolated));
    }
    Ok(())
}

#[test]
fn binding_an_existing_world_does_not_report_past_contacts() -> Result<()> {
    let mut scene = Runtime::default();
    let entities = bodies(&mut scene)?;
    let mut world = PhysicsWorld2d::new(Vec2::new(0.0, -9.81), STEP_SECONDS)?;
    let floor = world.insert_body(BodyDesc2d {
        kind: BodyKind::Static,
        position: -Vec2::Y,
        ..Default::default()
    })?;
    let ball = world.insert_body(BodyDesc2d::default())?;
    world.insert_shape(
        floor,
        Shape2d::Box {
            half_extents: Vec2::new(3.0, 0.2),
        },
        CollisionLayers::ALL,
    )?;
    world.insert_shape(ball, Shape2d::Ball { radius: 0.3 }, CollisionLayers::ALL)?;
    for _ in 0..120 {
        world.step();
    }
    assert!((-0.54..=-0.46).contains(&world.body_state(ball).unwrap().position.y));
    scene.bind_physics_2d(world, entities.into_iter().zip([floor, ball]).collect())?;
    scene.advance(Duration::from_millis(17))?;
    scene.with_physics_contacts(|contacts| assert!(contacts.is_empty()));
    Ok(())
}
