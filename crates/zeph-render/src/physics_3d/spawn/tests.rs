use std::collections::HashMap;

use serde_json::json;
use zeph_gameplay::runtime_entities::RayQuery3d;
use zeph_physics::{CharacterMotor3d, MotorConfig3d, MotorIntent3d, RayHit3d};
use zeph_scene::{Runtime, raycasts::RaycastSource3d};

use super::*;
use crate::{CharacterTriggerPhase, EntityScene};

fn solid_at(physics: &StandalonePhysics3d, center: Vec3) -> Result<Option<RayHit3d>> {
    Ok(physics
        .world
        .raycast_solids(center + Vec3::Y * 2.0, -Vec3::Y, 4.0, u32::MAX)?)
}

#[test]
fn spawned_rigid_body_branch_updates_rays_and_preserves_authored_state() -> Result<()> {
    let scene: EntityScene = serde_json::from_value(json!({"entities":[{
        "id":"authored","name":"Authored",
        "transform":{"translation":[-10,4,0]},
        "components":[
            {"type":"zeph/box-collider-3d","version":1},
            {"type":"zeph/rigid-body-3d","version":1}
        ]
    }]}))?;
    let mut runtime = Runtime::default();
    let authored = runtime.spawn(None, scene.entities[0].transform.local(), None, None)?;
    let mut physics = StandalonePhysics3d::new(
        &scene,
        &HashMap::from([(authored, "authored".to_owned())]),
        &[],
        true,
        true,
    )?
    .unwrap();
    let authored_handle = physics.script_ray_bindings.by_entity[&authored];
    physics
        .world
        .set_body_linear_velocity(authored_handle, Vec3::new(1.0, -2.0, 0.0))?;
    let before = physics.world.body_state(authored_handle).unwrap();
    let origin = Vec3::new(10.0, 6.0, 0.0);
    let root_local = LocalTransform {
        translation: origin,
        rotation: Quat::from_rotation_z(0.3),
        scale: Vec3::new(-2.0, 2.0, 2.0),
    };
    let root = runtime.spawn(None, root_local, None, None)?;
    let parent =
        Mat4::from_scale_rotation_translation(root_local.scale, root_local.rotation, Vec3::ZERO);
    let child_local = LocalTransform {
        translation: Vec3::X,
        scale: Vec3::splat(0.25),
        ..Default::default()
    };
    let sibling_local = LocalTransform {
        translation: Vec3::Z * 2.0,
        ..child_local
    };
    let child = runtime.spawn(Some(root), child_local, None, None)?;
    let sibling = runtime.spawn(Some(root), sibling_local, None, None)?;
    physics.register_spawned_bodies(
        origin,
        [
            (
                child,
                "pickup/body".to_owned(),
                SpawnRigidBody3d::new(child_local, Some(parent), 1.0)?,
            ),
            (
                sibling,
                "pickup/sibling".to_owned(),
                SpawnRigidBody3d::new(sibling_local, Some(parent), 0.0)?,
            ),
        ],
    )?;
    assert_eq!(physics.world.body_state(authored_handle), Some(before));
    let center = origin + parent.transform_point3(child_local.translation);
    let hit = solid_at(&physics, center)?.unwrap();
    let ray = RayQuery3d::new(
        (center + Vec3::Y * 2.0).to_array(),
        (-Vec3::Y).to_array(),
        4.0,
    );
    let source = physics.script_ray_source().unwrap();
    assert_eq!(source.cast(ray, root)?.unwrap().entity, Some(child));
    assert!(source.cast(ray, child)?.is_none());
    assert_eq!(physics.world.shape_body(hit.shape), Some(hit.body));

    physics.step(&mut runtime)?;
    let stable = physics.world.body_state(authored_handle).unwrap();
    assert_ne!(stable, before);
    let position = physics.world.body_state(hit.body).unwrap().position;
    assert!(position.y < center.y);
    let local = runtime.local_translation(child).unwrap();
    assert!((origin + parent.transform_point3(local)).abs_diff_eq(position, 2e-6));
    let sibling_center = origin + parent.transform_point3(sibling_local.translation);
    let sibling_hit = solid_at(&physics, sibling_center)?.unwrap();
    assert_eq!(
        sibling_hit.body,
        physics.script_ray_bindings.by_entity[&sibling]
    );

    physics.retire_spawned_bodies(&[root, sibling, child, authored])?;
    assert_eq!(physics.world.body_state(authored_handle), Some(stable));
    assert_eq!(
        physics
            .rigid_bodies
            .as_ref()
            .unwrap()
            .snapshots(&physics.world)
            .len(),
        1
    );
    for (center, hit) in [(center, hit), (sibling_center, sibling_hit)] {
        assert!(physics.world.body_state(hit.body).is_none());
        assert!(physics.world.shape_body(hit.shape).is_none());
        assert!(solid_at(&physics, center)?.is_none());
    }
    assert_eq!(physics.script_ray_bindings.by_entity.len(), 1);
    assert_eq!(physics.script_ray_bindings.by_body.len(), 1);
    Ok(())
}

#[test]
fn spawned_rigid_body_native_failure_rolls_back_the_batch() -> Result<()> {
    let mut runtime = Runtime::default();
    let first = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let second = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let mut physics =
        StandalonePhysics3d::new(&EntityScene::default(), &HashMap::new(), &[], true, true)?
            .unwrap();
    let valid = SpawnRigidBody3d::new(LocalTransform::default(), None, 1.0)?;
    let invalid = SpawnRigidBody3d {
        half_extents: Vec3::ZERO,
        ..valid
    };
    let origin = Vec3::Y * 5.0;
    let error = physics
        .register_spawned_bodies(
            origin,
            [
                (first, "first".into(), valid),
                (second, "second".into(), invalid),
            ],
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("insert dynamic Box Collider 3D on \"second\"")
    );
    assert!(physics.rigid_bodies.is_none());
    assert!(physics.script_ray_bindings.by_body.is_empty());
    assert!(physics.script_ray_bindings.by_entity.is_empty());
    assert!(solid_at(&physics, origin)?.is_none());

    physics.register_spawned_bodies(origin, [(first, "first".into(), valid)])?;
    let hit = solid_at(&physics, origin)?.unwrap();
    assert_eq!(physics.world.body_state(hit.body).unwrap().position, origin);
    Ok(())
}

#[test]
fn spawned_rigid_body_retirement_preserves_sensor_exit_and_drops_motor_support() -> Result<()> {
    let scene: EntityScene = serde_json::from_value(json!({"entities":[{
        "id":"gate","name":"Gate",
        "transform":{"translation":[0,3,0],"scale":[2,2,2]},
        "components":[{"type":"zeph/box-trigger-3d","version":1}]
    }]}))?;
    let mut runtime = Runtime::default();
    let gate = runtime.spawn(None, scene.entities[0].transform.local(), None, None)?;
    let actor = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let mut physics = StandalonePhysics3d::new(
        &scene,
        &HashMap::from([(gate, "gate".into())]),
        &[],
        false,
        true,
    )?
    .unwrap();
    let collider = LocalTransform {
        translation: Vec3::X * 5.0,
        scale: Vec3::splat(0.5),
        ..Default::default()
    };
    let origin = Vec3::Y * 3.0;
    physics.register_spawned_bodies(
        origin,
        [(
            actor,
            "actor".to_owned(),
            SpawnRigidBody3d::new(collider, None, 0.0)?,
        )],
    )?;
    let handle = physics.rigid_bodies.as_ref().unwrap().spawned[&actor];
    assert_eq!(physics.world.body_state(handle).unwrap().position, origin);
    physics.world.step();
    physics.rigid_triggers.capture_contacts(
        &mut physics.world,
        &physics.trigger_areas,
        physics.rigid_bodies.as_ref(),
        true,
    );
    let [(event, sensor, participant)] = physics.rigid_triggers.events.as_slice() else {
        panic!("expected exactly one native enter");
    };
    assert_eq!(event.phase, CharacterTriggerPhase::Entered);
    assert_eq!((*sensor, *participant), (gate, actor));
    let feet = origin + Vec3::Y * 0.52;
    let mut motor = CharacterMotor3d::new(MotorConfig3d::default(), feet)?;
    motor.respawn(&physics.world, feet)?;
    assert_eq!(motor.state().ground, Some(handle));

    physics.retire_spawned_bodies(&[actor])?;
    motor.step(&physics.world, MotorIntent3d::default())?;
    assert!(!motor.state().grounded);
    assert!(motor.state().ground.is_none());
    assert!(physics.rigid_bodies.is_none());
    for (tick, expected) in [(0, 1), (1, 0)] {
        physics.world.step();
        physics.rigid_triggers.capture_contacts(
            &mut physics.world,
            &physics.trigger_areas,
            None,
            true,
        );
        assert_eq!(physics.rigid_triggers.events.len(), expected, "tick {tick}");
        if let Some((event, sensor, participant)) = physics.rigid_triggers.events.first() {
            assert_eq!(event.phase, CharacterTriggerPhase::Exited);
            assert_eq!((*sensor, *participant), (gate, actor));
        }
        assert!(physics.rigid_triggers.retired.is_empty());
        physics.rigid_triggers.publish(&mut runtime);
        assert!(physics.rigid_triggers.events.is_empty());
    }
    Ok(())
}
