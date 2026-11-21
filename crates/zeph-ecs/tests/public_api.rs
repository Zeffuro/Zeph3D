use std::panic::{AssertUnwindSafe, catch_unwind};

use zeph_ecs::{AliasedQuery, Component, EntityError, World};

#[derive(Debug, PartialEq)]
struct Position(i32);

struct Velocity(i32);

fn assert_component<T: Component>() {}

#[test]
fn queries_and_structural_edits_use_engine_types() {
    assert_component::<Position>();
    let mut world = World::new();
    let moving = world.spawn((Position(10), Velocity(3)));
    let stationary = world.spawn((Position(25),));
    let empty = world.spawn(());
    assert_eq!(world.len(), 3);

    world
        .for_each_read_write::<Velocity, Position>(|id, velocity, position| {
            assert_eq!(id, moving);
            position.0 += velocity.0;
        })
        .unwrap();
    world.for_each_mut::<Position>(|_, position| position.0 *= 2);
    assert_eq!(*world.get::<Position>(moving).unwrap(), Position(26));
    assert_eq!(*world.get::<Position>(stationary).unwrap(), Position(50));
    assert!(
        matches!(world.get::<Position>(empty), Err(EntityError::MissingComponent { entity, .. }) if entity == empty)
    );

    world.insert(stationary, Velocity(7)).unwrap();
    let mut matches: Vec<_> = world
        .query_pair::<Position, Velocity>()
        .iter()
        .map(|(id, position, velocity)| (id, position.0, velocity.0))
        .collect();
    matches.sort_unstable_by_key(|&(id, _, _)| id);
    assert_eq!(matches, [(moving, 26, 3), (stationary, 50, 7)]);
    assert_eq!(world.remove::<Velocity>(moving).unwrap().0, 3);
    assert_eq!(world.query_pair::<Position, Velocity>().iter().count(), 1);
    world.insert(moving, Position(1)).unwrap();
    world.get_mut::<Position>(moving).unwrap().0 += 1;
    assert_eq!(*world.get::<Position>(moving).unwrap(), Position(2));
}

#[test]
fn worlds_reject_foreign_handles_even_with_same_allocation_history() {
    let mut first = World::new();
    let mut second = World::new();
    let local = first.spawn((Position(1),));
    let foreign = second.spawn((Position(2),));
    assert!(!first.contains(foreign));
    assert_ne!(local, foreign);
    assert_eq!(
        first.despawn(foreign),
        Err(EntityError::ForeignWorld(foreign))
    );
    assert_eq!(*first.get::<Position>(local).unwrap(), Position(1));
    assert_eq!(*second.get::<Position>(foreign).unwrap(), Position(2));
}

#[test]
fn invalid_duplicate_queries_and_bundles_leave_world_usable() {
    let mut world = World::new();
    let entity = world.spawn((Position(10),));
    assert!(matches!(
        world.for_each_read_write::<Position, Position>(|_, _, _| unreachable!()),
        Err(AliasedQuery { .. })
    ));
    assert!(catch_unwind(AssertUnwindSafe(|| world.spawn((Position(1), Position(2))))).is_err());
    assert_eq!(world.len(), 1);
    world
        .query_pair::<Position, Position>()
        .iter()
        .for_each(|(id, a, b)| {
            assert_eq!(id, entity);
            assert_eq!(a, b);
        });
    let second = world.spawn((Position(20),));
    assert_eq!(*world.get::<Position>(second).unwrap(), Position(20));
}
