use glam::Quat;
use serde_json::json;
use zeph_gameplay::GameplayValue;
use zeph_gameplay::runtime_entities::RayQuery3d;
use zeph_physics::{CharacterMotor3d, ContactKind, MotorConfig3d};
use zeph_scene::{Runtime, raycasts::RaycastSource3d};

use super::*;
use crate::{CharacterTriggerPhase, physics_3d::StandalonePhysics3d};

#[test]
fn rigid_bone_trigger_reaches_authored_connections_without_script_guests() -> Result<()> {
    let scene: EntityScene = serde_json::from_value(json!({
        "gameplay_values":{"score":0},
        "entities":[
            {"id":"rig","name":"Rig","visual":{"type":"skinned","asset":"anim/test"}},
            {"id":"bone","name":"Bone","parent":"rig","components":[
                {"type":"zeph/bone-trigger-3d","version":1,"fields":{"joint":"Joint","connections":[
                    {"event":"entered","variable":"score","action":{"type":"add_integer","amount":1}},
                    {"event":"exited","variable":"score","action":{"type":"add_integer","amount":10}}
                ]}}
            ]},
            {"id":"static","name":"Static","components":[
                {"type":"zeph/box-trigger-3d","version":1,"fields":{"connections":[
                    {"event":"entered","variable":"score","action":{"type":"add_integer","amount":100}}
                ]}}
            ]},
            {"id":"pickup","name":"Pickup","transform":{"scale":[0.2,0.2,0.2]},"components":[
                {"type":"zeph/box-collider-3d","version":1},
                {"type":"zeph/rigid-body-3d","version":1,"fields":{"gravity_scale":0}}
            ]}
        ]
    }))?;
    let mut runtime = Runtime::default();
    runtime.set_scoped_gameplay_values(scene.gameplay_values.clone(), &Default::default())?;
    assert!(!runtime.script_trigger_events_enabled());
    let rig = runtime.spawn(None, scene.entities[0].transform.local(), None, None)?;
    let bone = runtime.spawn(Some(rig), scene.entities[1].transform.local(), None, None)?;
    let fixed = runtime.spawn(None, scene.entities[2].transform.local(), None, None)?;
    let pickup = runtime.spawn(None, scene.entities[3].transform.local(), None, None)?;
    let ids = HashMap::from([
        (rig, "rig".into()),
        (bone, "bone".into()),
        (fixed, "static".into()),
        (pickup, "pickup".into()),
    ]);
    let mut physics = StandalonePhysics3d::new(&scene, &ids, &[], false, false)?.unwrap();
    let bounds = ObstacleBox {
        center: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        half_extents: Vec3::ONE,
    };
    physics.sync_bone_triggers(&[(bone, bounds)])?;
    physics.step(&mut runtime)?;
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(1))
    );
    assert_eq!(
        physics.rigid_bone_trigger_events().collect::<Vec<_>>(),
        [("bone", CharacterTriggerPhase::Entered)]
    );
    physics.step(&mut runtime)?;
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(1))
    );
    assert_eq!(physics.rigid_bone_trigger_events().count(), 0);
    physics.sync_bone_triggers(&[])?;
    physics.step(&mut runtime)?;
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(11))
    );
    assert_eq!(
        physics.rigid_bone_trigger_events().collect::<Vec<_>>(),
        [("bone", CharacterTriggerPhase::Exited)]
    );
    Ok(())
}

#[test]
fn bone_trigger_preserves_native_sensor_identity_through_motion_resize_and_hide() -> Result<()> {
    let mut scene = Runtime::default();
    let trigger = scene.spawn(None, Default::default(), None, None)?;
    let actor = scene.spawn(None, Default::default(), None, None)?;
    let mut world = PhysicsWorld3d::new(Vec3::ZERO, 1.0 / 60.0)?;
    let dynamic = world.insert_body(BodyDesc3d {
        position: Vec3::Y * 0.5,
        ..Default::default()
    })?;
    let actor_shape = world.insert_shape(
        dynamic,
        Shape3d::Ball { radius: 0.2 },
        CollisionLayers::new(1, u32::MAX),
    )?;
    let mut sensors = BoneTriggers::default();
    let sensor = BoneSensor::new(&mut world, 4)?;
    let (body, shape) = (sensor.body, sensor.shape);
    sensors.bodies.insert(trigger, sensor);
    let mut rays = ScriptRayBindings::new(true);
    rays.insert(body, trigger);
    let ray_at = |world: &PhysicsWorld3d, x, mask, include_sensors| {
        rays.source(world).unwrap().cast(
            RayQuery3d {
                origin: [x, 0.5, 3.0],
                direction: [0.0, 0.0, -1.0],
                distance: 6.0,
                mask,
                include_sensors,
                exclude_self: false,
            },
            actor,
        )
    };
    let one_contact = |world: &mut PhysicsWorld3d| {
        let mut events = world.drain_contact_events();
        let event = events.next().expect("one contact transition");
        assert!(events.next().is_none());
        event
    };
    let far = ObstacleBox {
        center: Vec3::new(3.0, 0.5, 0.0),
        rotation: Quat::IDENTITY,
        half_extents: Vec3::splat(0.3),
    };
    assert!(ray_at(&world, 0.0, 4, true)?.is_none());
    sensors.sync(&mut world, &[(trigger, far)])?;
    world.step();
    assert_eq!(ray_at(&world, 3.0, 4, true)?.unwrap().entity, Some(trigger));
    assert!(ray_at(&world, 3.0, 4, false)?.is_none());
    assert!(ray_at(&world, 3.0, 2, true)?.is_none());
    assert!(world.drain_contact_events().next().is_none());

    let near = ObstacleBox {
        center: Vec3::Y * 0.5,
        rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        half_extents: Vec3::new(0.8, 0.3, 0.25),
    };
    assert!(
        sensors
            .sync(&mut world, &[(trigger, near), (trigger, far)])
            .is_err()
    );
    assert!(ray_at(&world, 3.0, 4, true)?.is_some());
    assert!(ray_at(&world, 0.0, 4, true)?.is_none());
    sensors.sync(&mut world, &[(trigger, near)])?;
    world.step();
    assert!(ray_at(&world, 3.0, 4, true)?.is_none());
    let hit = ray_at(&world, 0.0, 4, true)?.unwrap();
    assert_eq!(hit.entity, Some(trigger));
    assert!((hit.distance - 2.2).abs() < 1e-4);
    let entered = one_contact(&mut world);
    assert_eq!(entered.kind, ContactKind::Started);
    assert!(entered.shapes.contains(&shape) && entered.shapes.contains(&actor_shape));
    assert_eq!(world.body_state(dynamic).unwrap().position, Vec3::Y * 0.5);
    let motor = CharacterMotor3d::new(MotorConfig3d::default(), Vec3::ZERO)?;
    let mut overlaps = Vec::new();
    motor.visit_sensor_overlaps(&world, 4, |hit| overlaps.push(hit))?;
    assert_eq!(overlaps, [body]);

    let larger = ObstacleBox {
        half_extents: Vec3::splat(0.85),
        ..near
    };
    sensors.sync(&mut world, &[(trigger, larger)])?;
    world.step();
    assert!(world.drain_contact_events().next().is_none());
    sensors.sync(&mut world, &[])?;
    world.step();
    assert!(ray_at(&world, 0.0, 4, true)?.is_none());
    let exited = one_contact(&mut world);
    assert_eq!(exited.kind, ContactKind::Stopped);
    assert_eq!(exited.shapes, entered.shapes);
    sensors.sync(&mut world, &[(trigger, near)])?;
    world.step();
    let returned = one_contact(&mut world);
    assert_eq!(returned.kind, ContactKind::Started);
    assert_eq!(returned.shapes, entered.shapes);
    assert_eq!(world.shape_body(shape), Some(body));
    Ok(())
}

#[cfg(any(feature = "luau", feature = "wasm"))]
mod spawned;
