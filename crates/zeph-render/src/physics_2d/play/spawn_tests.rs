use glam::{Vec2, Vec3};
use serde_json::json;
use zeph_physics::Shape2d;

use super::*;

fn rigid() -> Result<Entity> {
    Ok(serde_json::from_value(json!({
        "id": "pickup", "name": "Pickup",
        "transform": {"translation": [0.5, 0.75, 0.2]},
        "components": [
            {"type": "zeph/rigid-body-2d", "version": 1},
            {"type": "zeph/circle-collider-2d", "version": 1, "fields": {"radius": 0.15}}
        ]
    }))?)
}

fn sensor() -> Result<Entity> {
    Ok(serde_json::from_value(json!({
        "id": "sensor", "name": "Sensor",
        "components": [{"type": "zeph/box-collider-2d", "version": 1,
            "fields": {"sensor": true, "width": 20, "height": 20}}]
    }))?)
}

fn edge(sensor: &str, body: &str, phase: SensorPhase2d) -> SensorEvent2d {
    SensorEvent2d {
        sensor: sensor.into(),
        body: body.into(),
        phase,
    }
}

#[test]
fn spawned_physics_2d_preserves_survivors_and_delivers_one_retirement_exit() -> Result<()> {
    let mut runtime = Runtime::default();
    let mut keeper = rigid()?;
    keeper.id = "keeper".into();
    keeper.transform = serde_json::from_value(json!({"translation": [-3, 1, 0]}))?;
    let keeper_id = runtime.spawn(None, keeper.transform.local(), None, None)?;
    let sensor = sensor()?;
    let sensor_id = runtime.spawn(None, sensor.transform.local(), None, None)?;
    let scene = EntityScene {
        entities: vec![keeper, sensor],
        ..Default::default()
    };
    let ids = HashMap::from([(keeper_id, "keeper".into()), (sensor_id, "sensor".into())]);
    let mut physics = PhysicsScene2d::new(&scene, &ids)?;
    let actions = PlayerActions::default();
    physics.step(&actions, &mut runtime)?;
    assert_eq!(
        physics.snapshot().sensor_events,
        [edge("sensor", "keeper", SensorPhase2d::Entered)]
    );
    let keeper_body = physics.actors[0].body;
    let before = physics.world.body_state(keeper_body).unwrap();
    assert!(before.linear_velocity.y < 0.0);

    let mut parent = zeph_scene::LocalTransform {
        scale: Vec3::new(-2.0, 2.0, 1.0),
        rotation: Quat::from_rotation_z(0.5),
        ..Default::default()
    };
    let parent_world =
        Mat4::from_scale_rotation_translation(parent.scale, parent.rotation, parent.translation);
    let translation = Vec3::new(3.0, 0.0, 0.4);
    parent.translation = translation;
    let parent_id = runtime.spawn(None, parent, None, None)?;
    let pickup = rigid()?;
    let placed = world_matrix(&pickup, Some(parent_world))?;
    let prepared = SpawnBody2d::new(&pickup, placed, Some(parent_world))?.unwrap();
    let pickup_id = runtime.spawn(Some(parent_id), pickup.transform.local(), None, None)?;
    let other_id = runtime.spawn(None, pickup.transform.local(), None, None)?;
    let other = SpawnBody2d::new(&pickup, world_matrix(&pickup, None)?, None)?.unwrap();
    physics.register_spawned([
        (pickup_id, "spawn/a".into(), translation, prepared),
        (other_id, "spawn/b".into(), Vec3::new(5.0, 0.0, 0.0), other),
    ])?;
    assert_eq!(physics.world.body_state(keeper_body), Some(before));
    let pickup_body = physics.spawned[&pickup_id];
    let other_body = physics.spawned[&other_id];
    assert_eq!(
        physics.world.body_state(pickup_body).unwrap().position,
        (placed.w_axis.truncate() + translation).truncate()
    );

    physics.step(&actions, &mut runtime)?;
    assert_eq!(
        physics.snapshot().sensor_events,
        [
            edge("sensor", "spawn/a", SensorPhase2d::Entered),
            edge("sensor", "spawn/b", SensorPhase2d::Entered)
        ]
    );
    assert_eq!(
        physics.sensor_events.participants,
        [(sensor_id, pickup_id), (sensor_id, other_id)]
    );
    let local = runtime.local_translation(pickup_id).unwrap();
    let position = (parent_world.transform_point3(local) + translation).truncate();
    assert!(position.abs_diff_eq(
        physics.world.body_state(pickup_body).unwrap().position,
        1e-5
    ));

    let other_state = physics.world.body_state(other_body).unwrap();
    physics.retire_spawned(&[pickup_id, parent_id, keeper_id])?;
    assert!(physics.world.body_state(pickup_body).is_none());
    assert_eq!(physics.world.body_state(other_body), Some(other_state));
    assert_eq!(
        physics
            .actors
            .iter()
            .map(|actor| actor.body)
            .collect::<Vec<_>>(),
        [keeper_body, other_body]
    );
    assert_eq!(physics.movement_speed("spawn/a"), None);
    assert_eq!(physics.movement_speed("spawn/b"), Some(0.0));

    physics.step(&actions, &mut runtime)?;
    assert_eq!(
        physics.snapshot().sensor_events,
        [edge("sensor", "spawn/a", SensorPhase2d::Exited)]
    );
    assert_eq!(physics.sensor_events.participants, [(sensor_id, pickup_id)]);
    physics.step(&actions, &mut runtime)?;
    assert!(physics.snapshot().sensor_events.is_empty());
    Ok(())
}

#[test]
fn spawned_physics_2d_batch_rolls_back_after_native_shape_failure() -> Result<()> {
    let mut physics = PhysicsScene2d::new(&EntityScene::default(), &HashMap::new())?;
    let mut runtime = Runtime::default();
    let pickup = rigid()?;
    let setup = SpawnBody2d::new(&pickup, world_matrix(&pickup, None)?, None)?.unwrap();
    let first = runtime.spawn(None, pickup.transform.local(), None, None)?;
    let second = runtime.spawn(None, pickup.transform.local(), None, None)?;
    let mut invalid = setup;
    invalid.0.collider.shape = Shape2d::Ball { radius: 0.0 };
    let error = physics
        .register_spawned([
            (first, "spawn/first".into(), Vec3::ZERO, setup),
            (second, "spawn/invalid".into(), Vec3::X, invalid),
        ])
        .unwrap_err();
    assert_eq!(
        error.downcast_ref(),
        Some(&zeph_physics::PhysicsError::InvalidShape)
    );
    assert!(physics.spawned.is_empty());
    assert!(!physics.has_dynamic_bodies);
    assert!(!physics.has_movement());
    assert!(physics.movement_speed("spawn/first").is_none());
    assert!(
        physics
            .world
            .raycast_solids(Vec2::new(0.5, 2.0), -Vec2::Y, 5.0, u32::MAX)?
            .is_none()
    );
    physics.register_spawned([(first, "spawn/first".into(), Vec3::ZERO, setup)])?;
    physics.step(&PlayerActions::default(), &mut runtime)?;
    assert_eq!(physics.snapshot().bodies[0].entity, "spawn/first");
    Ok(())
}

#[test]
fn spawned_physics_2d_solid_collider_enters_and_leaves_motor_queries() -> Result<()> {
    let mut runtime = Runtime::default();
    let walker: Entity = serde_json::from_value(json!({
        "id": "walker", "name": "Walker",
        "components": [
            {"type": "zeph/character-body-2d", "version": 1},
            {"type": "zeph/top-down-movement", "version": 1},
            {"type": "zeph/circle-collider-2d", "version": 1, "fields": {"radius": 0.25}}
        ]
    }))?;
    let walker_id = runtime.spawn(None, walker.transform.local(), None, None)?;
    let scene = EntityScene {
        entities: vec![walker],
        ..Default::default()
    };
    let mut physics = PhysicsScene2d::new(&scene, &HashMap::from([(walker_id, "walker".into())]))?;
    let wall: Entity = serde_json::from_value(json!({
        "id": "wall", "name": "Wall",
        "components": [{"type": "zeph/box-collider-2d", "version": 1,
            "fields": {"width": 0.5, "height": 3.0}}]
    }))?;
    let wall_body = SpawnBody2d::new(&wall, world_matrix(&wall, None)?, None)?.unwrap();
    let wall_id = runtime.spawn(None, wall.transform.local(), None, None)?;
    physics.register_spawned([(wall_id, "spawn/wall".into(), Vec3::X, wall_body)])?;
    let walker = &physics.actors[0];
    let Motion::Character { shape, .. } = walker.motion else {
        panic!("walker should be kinematic");
    };
    let body = walker.body;
    let blocked = physics.world.move_character(body, shape, Vec2::X * 2.0)?;
    assert!((0.49..=0.5).contains(&blocked.x), "{blocked:?}");
    physics.retire_spawned(&[wall_id])?;
    let unblocked = physics.world.move_character(body, shape, Vec2::X * 2.0)?;
    assert!(unblocked.abs_diff_eq(Vec2::X * 2.0, 1e-5), "{unblocked:?}");
    Ok(())
}

#[test]
fn spawned_physics_2d_retires_sensor_and_actor_from_same_branch() -> Result<()> {
    let mut physics = PhysicsScene2d::new(&EntityScene::default(), &HashMap::new())?;
    let mut runtime = Runtime::default();
    let pickup = rigid()?;
    let sensor = sensor()?;
    let pickup_id = runtime.spawn(None, pickup.transform.local(), None, None)?;
    let sensor_id = runtime.spawn(None, sensor.transform.local(), None, None)?;
    let dynamic = SpawnBody2d::new(&pickup, world_matrix(&pickup, None)?, None)?.unwrap();
    let trigger = SpawnBody2d::new(&sensor, world_matrix(&sensor, None)?, None)?.unwrap();
    assert!(dynamic.is_dynamic() && trigger.is_sensor());
    physics.register_spawned([
        (sensor_id, "spawn/sensor".into(), Vec3::ZERO, trigger),
        (pickup_id, "spawn/actor".into(), Vec3::ZERO, dynamic),
    ])?;
    assert!(physics.has_triggers());
    let actions = PlayerActions::default();
    physics.step(&actions, &mut runtime)?;
    assert_eq!(
        physics.snapshot().sensor_events,
        [edge("spawn/sensor", "spawn/actor", SensorPhase2d::Entered)]
    );
    physics.retire_spawned(&[sensor_id, pickup_id])?;
    assert!(!physics.has_triggers());
    assert!(!physics.has_movement());
    assert!(!physics.has_dynamic_bodies);
    physics.step(&actions, &mut runtime)?;
    assert_eq!(
        physics.snapshot().sensor_events,
        [edge("spawn/sensor", "spawn/actor", SensorPhase2d::Exited)]
    );
    physics.step(&actions, &mut runtime)?;
    assert!(physics.snapshot().sensor_events.is_empty());
    Ok(())
}
