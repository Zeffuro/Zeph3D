use std::{any::type_name, time::Duration};

use zeph_ecs::EntityError;
use zeph_schedule::{AccessKind, AccessMode};

use super::*;
use crate::{LocalTransform, tests::ALLOCATIONS};

const STEP: Duration = Duration::from_nanos(16_666_667);

#[test]
fn warmed_gameplay_writes_reuse_storage_and_follow_archetype_changes() -> Result<()> {
    let mut scene = Runtime::default();
    let a = scene.spawn(None, LocalTransform::default(), None, None)?;
    let b = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.drive_fixed_gameplay("move", (a, b, 0), |(a, b, tick), _, _, _, effects| {
        *tick += 1;
        for i in 0..8 {
            let distance = (*tick * 10 + i) as f32;
            effects.set_translation(*a, Vec3::X * distance);
            effects.set_translation(*b, Vec3::Y * distance);
        }
    });
    scene.advance(STEP)?;
    scene.insert_component(a, 1_u32)?;
    scene.advance(STEP)?;
    ALLOCATIONS.set(Some(0));
    let result = scene.advance(STEP);
    let allocations = ALLOCATIONS.replace(None);
    result?;
    assert_eq!(allocations, Some(0));
    for (id, axis) in [(a, Vec3::X), (b, Vec3::Y)] {
        let pose = scene.world.get::<Pose>(id)?;
        assert_eq!(pose.previous.translation, axis * 36.);
        assert_eq!(pose.current.translation, axis * 37.);
    }
    Ok(())
}

#[test]
fn failed_translations_keep_the_prefix_and_drain_the_tail() -> Result<()> {
    let mut scene = Runtime::default();
    let stale = scene.world.spawn(());
    scene.world.despawn(stale)?;
    let live = scene.spawn(None, LocalTransform::default(), None, None)?;
    let missing = scene.world.spawn(());
    let foreign = Runtime::default().spawn(None, LocalTransform::default(), None, None)?;
    scene.add_fixed_system("write", Access::new().write::<Pose>(), move |context| {
        for count in [4, 8, 64] {
            for (id, expected) in [
                (foreign, Some(EntityError::ForeignWorld(foreign))),
                (
                    missing,
                    Some(EntityError::MissingComponent {
                        entity: missing,
                        component: type_name::<Pose>(),
                    }),
                ),
                (stale, Some(EntityError::NoSuchEntity(stale))),
                (live, None),
            ] {
                let mut effects = FixedGameplayEffects::default();
                effects.set_translation(live, Vec3::X);
                effects.set_translation(live, Vec3::Y);
                effects.set_translation(id, Vec3::NAN);
                for _ in 3..count {
                    effects.set_translation(live, Vec3::Z);
                }
                let error = effects.apply(context).unwrap_err();
                if let Some(expected) = expected {
                    assert!(matches!(
                        error.downcast_ref::<SystemError>(),
                        Some(SystemError::Entity(actual)) if *actual == expected
                    ));
                } else {
                    assert_eq!(error.to_string(), "invalid fixed-step translation");
                }
                assert!(effects.translations.is_empty());
                let pose = context.components.get::<Pose>(live)?;
                assert_eq!(pose.previous.translation, Vec3::X);
                assert_eq!(pose.current.translation, Vec3::Y);
            }
        }
        Ok(())
    });
    scene.advance(STEP)?;
    Ok(())
}

#[test]
fn batched_translations_require_declared_pose_writes() -> Result<()> {
    let mut scene = Runtime::default();
    let id = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.add_fixed_system("read", Access::new().read::<Pose>(), move |context| {
        let mut effects = FixedGameplayEffects::default();
        for _ in 0..8 {
            effects.set_translation(id, Vec3::Z);
        }
        let error = effects.apply(context).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<SystemError>(),
            Some(SystemError::Undeclared {
                kind: AccessKind::Component,
                mode: AccessMode::Write,
                type_name: name,
            }) if *name == type_name::<Pose>()
        ));
        assert!(effects.translations.is_empty());
        assert_eq!(
            context.components.get::<Pose>(id)?.current.translation,
            Vec3::ZERO
        );
        Ok(())
    });
    scene.advance(STEP)?;
    Ok(())
}
