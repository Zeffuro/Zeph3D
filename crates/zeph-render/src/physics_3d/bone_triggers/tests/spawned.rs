use zeph_gameplay::GameplayValueAction;

use super::*;
use crate::physics_3d::SpawnRigidBody3d;

fn bounds() -> ObstacleBox {
    ObstacleBox {
        center: Vec3::Y * 0.5,
        rotation: Quat::IDENTITY,
        half_extents: Vec3::ONE,
    }
}

#[test]
fn spawned_bone_trigger_retires_ray_and_last_rigid_overlap_once() -> Result<()> {
    use CharacterTriggerPhase::{Entered, Exited};

    let mut runtime = Runtime::default();
    runtime.set_scoped_gameplay_values(
        [("score".into(), GameplayValue::Integer(0))].into(),
        &Default::default(),
    )?;
    let spawn = |runtime: &mut Runtime| runtime.spawn(None, Default::default(), None, None);
    let sensor = spawn(&mut runtime)?;
    let actor = spawn(&mut runtime)?;
    let rejected = spawn(&mut runtime)?;
    let mut physics =
        StandalonePhysics3d::new(&EntityScene::default(), &HashMap::new(), &[], true, true)?
            .unwrap();
    let recipe = SpawnBoneTrigger3d {
        membership: 4,
        connections: [(Entered, 1, true), (Exited, 10, false)]
            .map(|(event, amount, once)| TriggerConnection {
                event,
                variable: "score".into(),
                action: GameplayValueAction::AddInteger { amount },
                once,
                character_2d_only: false,
            })
            .into(),
    };
    physics.register_spawned_bone_triggers([(sensor, "runtime/0/1".into(), &recipe)])?;
    assert!(
        physics
            .register_spawned_bone_triggers([
                (rejected, "runtime/1/1".into(), &recipe),
                (sensor, "runtime/1/2".into(), &recipe),
            ])
            .is_err()
    );
    assert!(!physics.bone_triggers.bodies.contains_key(&rejected));
    physics.register_spawned_bone_triggers([(rejected, "runtime/1/1".into(), &recipe)])?;
    physics.retire_spawned_bodies(&[rejected])?;

    let rigid = SpawnRigidBody3d::new(Default::default(), None, 0.0)?;
    physics.register_spawned_bodies(bounds().center, [(actor, "actor".into(), rigid)])?;
    let mut ray = RayQuery3d::new([0.0, 0.5, 3.0], [0.0, 0.0, -1.0], 6.0);
    ray.mask = 4;
    ray.include_sensors = true;
    let cast =
        |physics: &StandalonePhysics3d| physics.script_ray_source().unwrap().cast(ray, actor);
    assert!(cast(&physics)?.is_none());
    let native_handle = physics.bone_triggers.bodies[&sensor].body;
    physics.sync_bone_triggers(&[(sensor, bounds())])?;
    physics.step(&mut runtime)?;
    assert_eq!(cast(&physics)?.unwrap().entity, Some(sensor));
    assert_eq!(
        physics.rigid_bone_trigger_events().collect::<Vec<_>>(),
        [("runtime/0/1", Entered)]
    );
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(1))
    );

    physics.sync_bone_triggers(&[])?;
    physics.step(&mut runtime)?;
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(11))
    );
    physics.sync_bone_triggers(&[(sensor, bounds())])?;
    physics.step(&mut runtime)?;
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(11))
    );
    physics.retire_spawned_bodies(&[sensor, actor])?;
    assert!(cast(&physics)?.is_none());
    assert!(physics.world.body_state(native_handle).is_none());
    assert!(!physics.trigger_areas.has_triggers());
    assert!(physics.rigid_bodies.is_none());
    physics.step(&mut runtime)?;
    assert_eq!(
        physics.rigid_bone_trigger_events().collect::<Vec<_>>(),
        [("runtime/0/1", Exited)]
    );
    physics.step(&mut runtime)?;
    assert_eq!(physics.rigid_bone_trigger_events().count(), 0);
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(21))
    );

    let replacement = spawn(&mut runtime)?;
    let next_actor = spawn(&mut runtime)?;
    physics.register_spawned_bone_triggers([(replacement, "runtime/2/1".into(), &recipe)])?;
    physics.register_spawned_bodies(bounds().center, [(next_actor, "next".into(), rigid)])?;
    physics.sync_bone_triggers(&[(replacement, bounds())])?;
    physics.step(&mut runtime)?;
    assert_eq!(
        physics.rigid_bone_trigger_events().collect::<Vec<_>>(),
        [("runtime/2/1", Entered)]
    );
    assert_eq!(
        runtime.gameplay_value("score"),
        Some(GameplayValue::Integer(22))
    );
    Ok(())
}

#[test]
fn spawned_bone_trigger_motor_keeps_overlap_order_after_replacement() -> Result<()> {
    use CharacterTriggerPhase::{Entered, Exited};

    let mut runtime = Runtime::default();
    let old = runtime.spawn(None, Default::default(), None, None)?;
    let steady = runtime.spawn(None, Default::default(), None, None)?;
    let next = runtime.spawn(None, Default::default(), None, None)?;
    let actor = runtime.spawn(None, Default::default(), None, None)?;
    let mut physics =
        StandalonePhysics3d::new(&EntityScene::default(), &HashMap::new(), &[], false, true)?
            .unwrap();
    let mut tracked = physics.trigger_areas.hierarchy_tracker();
    let motor = CharacterMotor3d::new(MotorConfig3d::default(), Vec3::ZERO)?;
    let recipe = SpawnBoneTrigger3d {
        membership: 4,
        connections: Vec::new(),
    };
    physics.register_spawned_bone_triggers([
        (old, "runtime/0/1".into(), &recipe),
        (steady, "runtime/1/1".into(), &recipe),
    ])?;
    physics.sync_bone_triggers(&[(old, bounds()), (steady, bounds())])?;
    physics.step(&mut runtime)?;
    tracked.update(&physics.world, &motor, false, &physics.trigger_areas)?;
    assert_eq!(
        tracked.overlapping(&physics.trigger_areas),
        ["runtime/0/1", "runtime/1/1"]
    );

    physics.retire_spawned_bodies(&[old])?;
    assert_eq!(tracked.overlapping(&physics.trigger_areas), ["runtime/1/1"]);
    physics.register_spawned_bone_triggers([(next, "runtime/2/1".into(), &recipe)])?;
    physics.sync_bone_triggers(&[(steady, bounds()), (next, bounds())])?;
    physics.step(&mut runtime)?;
    tracked.update(&physics.world, &motor, false, &physics.trigger_areas)?;
    assert_eq!(
        tracked
            .script_events(actor)
            .map(|event| (event.trigger, event.phase, event.trigger_entity))
            .collect::<Vec<_>>(),
        [
            ("runtime/0/1", Exited, Some(old)),
            ("runtime/2/1", Entered, Some(next)),
        ]
    );
    assert_eq!(
        tracked.overlapping(&physics.trigger_areas),
        ["runtime/1/1", "runtime/2/1"]
    );

    physics.retire_spawned_bodies(&[next, steady])?;
    physics.step(&mut runtime)?;
    tracked.update(&physics.world, &motor, false, &physics.trigger_areas)?;
    assert_eq!(
        tracked
            .events()
            .iter()
            .map(|event| (event.trigger.as_ref(), event.phase))
            .collect::<Vec<_>>(),
        [("runtime/1/1", Exited), ("runtime/2/1", Exited)]
    );
    tracked.update(&physics.world, &motor, false, &physics.trigger_areas)?;
    assert!(tracked.events().is_empty());
    assert!(tracked.overlapping(&physics.trigger_areas).is_empty());
    Ok(())
}
