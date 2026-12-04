use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use zeph_ecs::World;
use zeph_schedule::{
    Access, AccessKind, AccessMode, Phase, Resources, Schedule, ScheduleError, SystemError,
};

struct Position(i32);
struct Accumulated(i32);
struct Counter(u32);
struct Input(i32);

fn run_workload(mut schedule: Schedule) -> (i32, i32, u32) {
    let mut world = World::new();
    let entity = world.spawn((Position(0), Accumulated(0), Counter(0)));
    let mut resources = Resources::new();
    resources.insert(Input(2));

    schedule.add_system(
        Phase::FixedUpdate,
        "movement",
        Access::new().read_resource::<Input>().write::<Position>(),
        |context| {
            let input = context.resources.get::<Input>()?;
            context
                .components
                .for_each_mut::<Position>(|_, position| position.0 += input.0)
        },
    );
    schedule.add_system(
        Phase::FixedUpdate,
        "accumulate",
        Access::new().read::<Position>().write::<Accumulated>(),
        |context| {
            context
                .components
                .for_each_read_write::<Position, Accumulated>(|_, position, accumulated| {
                    accumulated.0 += position.0;
                })
        },
    );
    schedule.add_system(
        Phase::FixedUpdate,
        "double",
        Access::new().write::<Accumulated>(),
        |context| {
            context
                .components
                .for_each_mut::<Accumulated>(|_, accumulated| accumulated.0 *= 2)
        },
    );
    schedule.add_system(
        Phase::FixedUpdate,
        "count",
        Access::new().write::<Counter>(),
        |context| {
            context
                .components
                .for_each_mut::<Counter>(|_, counter| counter.0 += 1)
        },
    );
    let frame = schedule
        .advance(Duration::from_millis(100), &mut world, &mut resources)
        .unwrap();
    assert_eq!(frame.fixed_steps, 6);
    (
        world.get::<Position>(entity).unwrap().0,
        world.get::<Accumulated>(entity).unwrap().0,
        world.get::<Counter>(entity).unwrap().0,
    )
}

#[test]
fn serial_and_parallel_preserve_conflict_chain() {
    let serial = run_workload(Schedule::new());
    let parallel = run_workload(Schedule::parallel(NonZeroUsize::new(2).unwrap()).unwrap());
    assert_eq!(serial, (12, 480, 6));
    assert_eq!(parallel, serial);
}

#[test]
fn fixed_commit_updates_structure_before_the_next_tick_and_extraction() {
    let mut schedule = Schedule::new();
    let mut world = World::new();
    let mut resources = Resources::new();
    let extracted = Arc::new(Mutex::new(Vec::new()));
    let samples = Arc::clone(&extracted);
    schedule.add_system(
        Phase::FixedUpdate,
        "step",
        Access::new().write::<Position>(),
        |ctx| {
            ctx.components
                .for_each_mut::<Position>(|_, position| position.0 += 1)
        },
    );
    schedule.add_system(
        Phase::Extract,
        "sample",
        Access::new().read::<Position>(),
        move |ctx| {
            let mut positions = samples.lock().unwrap();
            positions.extend(
                ctx.components
                    .query::<Position>()?
                    .iter()
                    .map(|(_, pos)| pos.0),
            );
            positions.sort_unstable();
            Ok(())
        },
    );
    let mut committed = Vec::new();
    let frame = schedule
        .advance_with_fixed_commit(
            Duration::from_millis(50),
            &mut world,
            &mut resources,
            |world, _, time| {
                committed.push(time.tick);
                world.spawn((Position((time.tick as i32) * 10),));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(frame.fixed_steps, 3);
    assert_eq!(committed, [1, 2, 3]);
    assert_eq!(*extracted.lock().unwrap(), [12, 21, 30]);
}

#[test]
fn independent_systems_overlap_while_writing_the_same_archetype() {
    let mut schedule = Schedule::parallel(NonZeroUsize::new(2).unwrap()).unwrap();
    let arrivals = Arc::new((Mutex::new(0), Condvar::new()));

    let rendezvous = |arrivals: &(Mutex<usize>, Condvar)| {
        let (count, signal) = arrivals;
        let mut count = count.lock().unwrap();
        *count += 1;
        signal.notify_all();
        let (_count, wait) = signal
            .wait_timeout_while(count, Duration::from_secs(5), |count| *count < 2)
            .unwrap();
        assert!(
            !wait.timed_out(),
            "independent systems did not run concurrently"
        );
    };
    let position_arrivals = arrivals.clone();
    schedule.add_system(
        Phase::FixedUpdate,
        "position",
        Access::new().write::<Position>(),
        move |context| {
            context.components.for_each_mut::<Position>(|_, position| {
                rendezvous(&position_arrivals);
                position.0 += 1;
            })
        },
    );
    schedule.add_system(
        Phase::FixedUpdate,
        "counter",
        Access::new().write::<Counter>(),
        move |context| {
            context.components.for_each_mut::<Counter>(|_, counter| {
                rendezvous(&arrivals);
                counter.0 += 1;
            })
        },
    );

    let mut world = World::new();
    let entity = world.spawn((Position(0), Counter(0)));
    schedule
        .advance(Duration::from_millis(17), &mut world, &mut Resources::new())
        .unwrap();
    assert_eq!(world.get::<Position>(entity).unwrap().0, 1);
    assert_eq!(world.get::<Counter>(entity).unwrap().0, 1);
}

#[test]
fn undeclared_write_fails_before_mutating_and_interruption_prevents_replay() {
    let mut schedule = Schedule::parallel(NonZeroUsize::new(2).unwrap()).unwrap();
    let mut world = World::new();
    let entity = world.spawn((Position(0), Counter(0)));
    let mut resources = Resources::new();
    schedule.add_system(
        Phase::FixedUpdate,
        "valid",
        Access::new().write::<Counter>(),
        |context| {
            context
                .components
                .for_each_mut::<Counter>(|_, counter| counter.0 += 1)
        },
    );
    schedule.add_system(
        Phase::FixedUpdate,
        "undeclared",
        Access::new().read::<Position>(),
        |context| {
            context
                .components
                .for_each_mut::<Position>(|_, position| position.0 += 1)
        },
    );
    schedule.add_system(
        Phase::FixedUpdate,
        "dependent",
        Access::new().write::<Position>(),
        |context| {
            context
                .components
                .for_each_mut::<Position>(|_, position| position.0 += 10)
        },
    );
    let elapsed = Duration::from_millis(17);
    let error = schedule
        .advance(elapsed, &mut world, &mut resources)
        .unwrap_err();
    assert!(matches!(error, ScheduleError::System {
        phase: Phase::FixedUpdate, name, cause: SystemError::Undeclared {
            kind: AccessKind::Component, mode: AccessMode::Write, ..
        },
    } if name.as_ref() == "undeclared"));
    assert_eq!(world.get::<Position>(entity).unwrap().0, 0);
    assert_eq!(world.get::<Counter>(entity).unwrap().0, 1);
    assert!(matches!(
        schedule.advance(elapsed, &mut world, &mut resources),
        Err(ScheduleError::Interrupted)
    ));
    assert_eq!(world.get::<Counter>(entity).unwrap().0, 1);
}

#[test]
fn phases_run_in_order_after_exact_fixed_steps() {
    struct Trace(Vec<(Phase, u64)>);
    let mut schedule = Schedule::new();
    let mut world = World::new();
    let mut resources = Resources::new();
    resources.insert(Trace(Vec::new()));
    let phases = [
        Phase::FixedUpdate,
        Phase::FrameUpdate,
        Phase::Extract,
        Phase::RenderPrepare,
        Phase::RenderExecute,
    ];
    for phase in phases.into_iter().rev() {
        schedule.add_system(
            phase,
            "trace",
            Access::new().write_resource::<Trace>(),
            move |context| {
                let tick = context.time().tick;
                context.resources.get_mut::<Trace>()?.0.push((phase, tick));
                Ok(())
            },
        );
    }
    let first = schedule
        .advance(Duration::from_nanos(16_666_666), &mut world, &mut resources)
        .unwrap();
    assert_eq!(first.fixed_steps, 0);
    assert!(first.time.interpolation_alpha < 1.0);
    let next = schedule
        .advance(Duration::from_nanos(1), &mut world, &mut resources)
        .unwrap();
    assert_eq!(next.fixed_steps, 1);
    let expected: Vec<_> = phases[1..]
        .iter()
        .map(|&phase| (phase, 0))
        .chain(phases.iter().map(|&phase| (phase, 1)))
        .collect();
    assert_eq!(resources.get::<Trace>().unwrap().0, expected);
}

#[test]
fn fixed_replay_matches_regardless_of_elapsed_partition_and_catch_up() {
    fn replay(frames: impl IntoIterator<Item = Duration>) -> Vec<(u64, u64)> {
        struct Replay(Vec<(u64, u64)>);
        let mut schedule = Schedule::new();
        let mut world = World::new();
        let mut resources = Resources::new();
        resources.insert(Replay(Vec::new()));
        let entity = world.spawn((Position(7),));
        schedule.set_max_fixed_steps(NonZeroU32::new(3).unwrap());
        schedule.add_system(
            Phase::FixedUpdate,
            "replay",
            Access::new().write::<Position>().write_resource::<Replay>(),
            move |context| {
                let time = context.time();
                let mut position = context.components.get_mut::<Position>(entity)?;
                position.0 = position.0.wrapping_mul(31).wrapping_add(time.tick as i32);
                context
                    .resources
                    .get_mut::<Replay>()?
                    .0
                    .push((time.delta_seconds.to_bits(), position.0 as u64));
                Ok(())
            },
        );
        let mut pending = 0;
        for elapsed in frames {
            let frame = schedule
                .advance(elapsed, &mut world, &mut resources)
                .unwrap();
            assert!(frame.fixed_steps <= 3);
            if frame.pending_ticks > 0 {
                assert_eq!(frame.time.interpolation_alpha, 1.0);
            }
            pending = frame.pending_ticks;
        }
        while pending > 0 {
            let frame = schedule
                .advance(Duration::ZERO, &mut world, &mut resources)
                .unwrap();
            assert!(frame.pending_ticks < pending);
            pending = frame.pending_ticks;
        }
        let trace = resources.get::<Replay>().unwrap().0.clone();
        assert_eq!(trace.len(), 60);
        assert!(
            trace
                .iter()
                .all(|&(dt, _)| dt == (1.0_f64 / 60.0).to_bits())
        );
        trace
    }

    assert_eq!(
        replay([Duration::from_secs(1)]),
        replay([Duration::from_millis(10); 100])
    );
}
