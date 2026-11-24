use super::*;
use std::convert::Infallible;

const SOURCE: Combatant = Combatant { id: 1, team: 0 };
const RAY: AbilityConfig = AbilityConfig {
    targeting: Targeting::Ray { range: 10.0 },
    damage: 4,
    cooldown_ticks: 3,
};
const BURST: AbilityConfig = AbilityConfig {
    targeting: Targeting::Burst { radius: 5.0 },
    ..RAY
};

fn enemy(id: u32, position: Vec3) -> AbilityTarget {
    AbilityTarget {
        combatant: Combatant { id, team: 1 },
        position,
        radius: 1.0,
        alive: true,
    }
}

fn clear(_: AbilitySegment) -> Result<bool, Infallible> {
    Ok(false)
}

#[test]
fn clock_accepts_tick_zero_and_exact_boundary_even_after_a_miss()
-> Result<(), Box<dyn std::error::Error>> {
    let mut clock = AbilityClock::new(RAY.cooldown_ticks)?;
    let mut hits = Vec::new();
    assert!(clock.try_use(0));
    resolve_targets(RAY, SOURCE, Vec3::ZERO, Vec3::X, &[], clear, &mut hits)?;
    assert!(hits.is_empty());
    assert!(!clock.try_use(0));
    assert_eq!(clock.remaining(2), 1);
    assert!(!clock.try_use(2));
    assert!(clock.try_use(3));
    assert!(!clock.try_use(1));
    clock.reset();
    assert!(clock.try_use(u64::MAX - 2));
    assert_eq!(clock.remaining(u64::MAX), 1);
    assert!(!clock.try_use(u64::MAX));
    clock.reset();
    assert_eq!(clock.remaining(0), 0);
    assert!(clock.try_use(0));
    Ok(())
}

#[test]
fn health_checks_canonical_recipient_and_saturates_damage() -> Result<(), AbilityError> {
    let target = enemy(2, Vec3::ZERO).combatant;
    let request = DamageRequest {
        source: SOURCE,
        recipient: target,
        amount: 4,
    };
    let mut health = Health::new(6)?;
    assert!(!health.apply(Combatant { id: 3, ..target }, request));
    assert!(!health.apply(Combatant { team: 0, ..target }, request));
    for rejected in [
        DamageRequest {
            source: target,
            ..request
        },
        DamageRequest {
            source: Combatant { id: 3, ..target },
            ..request
        },
        DamageRequest {
            source: Combatant { id: 0, ..SOURCE },
            ..request
        },
        DamageRequest {
            amount: 0,
            ..request
        },
    ] {
        assert!(!health.apply(target, rejected));
    }
    assert_eq!(health.current(), health.maximum());
    assert!(health.alive());
    assert!(health.apply(target, request));
    assert_eq!(health.current(), 2);
    assert!(health.apply(target, request));
    assert_eq!(health.current(), 0);
    assert!(!health.alive());
    assert!(!health.apply(target, request));
    health.reset();
    assert_eq!(health.current(), 6);
    Ok(())
}

#[test]
fn ray_prefers_nearest_surface_then_id_and_checks_only_its_segment()
-> Result<(), ResolveError<Infallible>> {
    let targets = [
        enemy(7, Vec3::X * 5.0),
        AbilityTarget {
            radius: 3.0,
            ..enemy(3, Vec3::X * 6.0)
        },
        enemy(4, Vec3::X * 4.0),
        enemy(2, -Vec3::X * 2.0),
    ];
    let mut hits = Vec::with_capacity(targets.len());
    let original_buffer = hits.as_ptr();
    let mut checks = 0;
    let obstruction = |segment: AbilitySegment| {
        checks += 1;
        assert_eq!(segment.origin, Vec3::ZERO);
        assert_eq!(segment.direction, Vec3::X);
        assert_eq!(segment.distance, 3.0);
        Ok(false)
    };
    resolve_targets(
        RAY,
        SOURCE,
        Vec3::ZERO,
        3.0 * Vec3::X,
        &targets,
        obstruction,
        &mut hits,
    )?;
    assert_eq!(checks, 1);
    assert_eq!(hits.as_ptr(), original_buffer);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].request.recipient.id, 3);
    assert_eq!(hits[0].request.amount, 4);
    assert_eq!(hits[0].position, 3.0 * Vec3::X);

    resolve_targets(
        RAY,
        SOURCE,
        Vec3::ZERO,
        Vec3::X,
        &targets,
        |_| Ok(true),
        &mut hits,
    )?;
    assert!(hits.is_empty());
    Ok(())
}

#[test]
fn ray_tangency_exact_range_and_deleted_target() -> Result<(), ResolveError<Infallible>> {
    let mut hits = Vec::new();
    let target = enemy(2, Vec3::new(10.0, 1.0, 0.0));
    resolve_targets(
        RAY,
        SOURCE,
        Vec3::ZERO,
        Vec3::X,
        &[target],
        clear,
        &mut hits,
    )?;
    assert_eq!(hits[0].distance, 10.0);
    assert_eq!(hits[0].position, 10.0 * Vec3::X);
    let outside = enemy(2, Vec3::new(10.01, 1.0, 0.0));
    resolve_targets(
        RAY,
        SOURCE,
        Vec3::ZERO,
        Vec3::X,
        &[outside],
        clear,
        &mut hits,
    )?;
    assert!(hits.is_empty());

    let origin = enemy(2, Vec3::ZERO);
    resolve_targets(
        RAY,
        SOURCE,
        Vec3::ZERO,
        Vec3::X,
        &[origin],
        |_| unreachable!(),
        &mut hits,
    )?;
    assert_eq!(hits[0].distance, 0.0);
    resolve_targets(RAY, SOURCE, Vec3::ZERO, Vec3::X, &[], clear, &mut hits)?;
    assert!(hits.is_empty());
    Ok(())
}

#[test]
fn burst_filters_and_sorts_even_with_unsorted_snapshots() -> Result<(), ResolveError<Infallible>> {
    let targets = [
        enemy(9, Vec3::X * 5.0),
        enemy(SOURCE.id, Vec3::ZERO),
        enemy(8, Vec3::X * 5.01),
        AbilityTarget {
            combatant: Combatant { id: 4, ..SOURCE },
            ..enemy(4, Vec3::ZERO)
        },
        AbilityTarget {
            alive: false,
            ..enemy(6, Vec3::ZERO)
        },
        enemy(11, Vec3::splat(f32::NAN)),
        AbilityTarget {
            radius: f32::INFINITY,
            ..enemy(12, Vec3::X)
        },
        enemy(2, Vec3::ZERO),
        enemy(5, Vec3::NEG_X),
    ];
    let mut hits = Vec::new();
    resolve_targets(
        BURST,
        SOURCE,
        Vec3::ZERO,
        Vec3::ZERO,
        &targets,
        |segment| Ok(segment.direction == Vec3::NEG_X),
        &mut hits,
    )?;
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].request.recipient.id, 2);
    assert_eq!(hits[1].request.recipient.id, 9);
    assert_eq!(hits[1].distance, 5.0);
    assert_eq!(hits[1].position, Vec3::X * 5.0);
    Ok(())
}

#[test]
fn malformed_actions_duplicate_ids_and_query_errors_clear_stale_hits()
-> Result<(), ResolveError<Infallible>> {
    assert_eq!(
        AbilityClock::new(0),
        Err(AbilityError::Setting("cooldown_ticks"))
    );
    assert_eq!(Health::new(0), Err(AbilityError::Setting("maximum health")));
    let target = enemy(2, Vec3::X * 2.0);
    let mut hits = Vec::new();
    for (config, source, origin, direction, expected) in [
        (
            AbilityConfig { damage: 0, ..RAY },
            SOURCE,
            Vec3::ZERO,
            Vec3::X,
            AbilityError::Setting("damage"),
        ),
        (
            AbilityConfig {
                targeting: Targeting::Ray {
                    range: f32::INFINITY,
                },
                ..RAY
            },
            SOURCE,
            Vec3::ZERO,
            Vec3::X,
            AbilityError::Setting("range"),
        ),
        (
            AbilityConfig {
                targeting: Targeting::Burst { radius: -1.0 },
                ..RAY
            },
            SOURCE,
            Vec3::ZERO,
            Vec3::X,
            AbilityError::Setting("radius"),
        ),
        (
            RAY,
            Combatant { id: 0, ..SOURCE },
            Vec3::ZERO,
            Vec3::X,
            AbilityError::InvalidSource,
        ),
        (
            RAY,
            SOURCE,
            Vec3::ZERO,
            Vec3::ZERO,
            AbilityError::InvalidPose,
        ),
        (
            BURST,
            SOURCE,
            Vec3::NAN,
            Vec3::ZERO,
            AbilityError::InvalidPose,
        ),
    ] {
        resolve_targets(
            RAY,
            SOURCE,
            Vec3::ZERO,
            Vec3::X,
            &[target],
            clear,
            &mut hits,
        )?;
        assert_eq!(
            resolve_targets(
                config,
                source,
                origin,
                direction,
                &[target],
                clear,
                &mut hits
            ),
            Err(ResolveError::Input(expected))
        );
        assert!(hits.is_empty());
    }

    let middle = enemy(3, Vec3::ZERO);
    for targets in [[target, middle, middle], [middle, target, middle]] {
        assert_eq!(
            resolve_targets(RAY, SOURCE, Vec3::ZERO, Vec3::X, &targets, clear, &mut hits),
            Err(ResolveError::Input(AbilityError::DuplicateId(3)))
        );
    }
    assert_eq!(
        resolve_targets(
            BURST,
            SOURCE,
            Vec3::ZERO,
            Vec3::ZERO,
            &[middle, target],
            |_| Err("query failed"),
            &mut hits,
        ),
        Err(ResolveError::Obstruction("query failed"))
    );
    assert!(hits.is_empty());
    Ok(())
}
