use std::hash::{DefaultHasher, Hash, Hasher};
use std::hint::black_box;
use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
use zeph_physics::{
    BodyDesc2d, BodyDesc3d, BodyKind, CollisionLayers, ContactKind, PhysicsWorld2d, PhysicsWorld3d,
    Shape2d, Shape3d,
};

const DT: f32 = 1.0 / 60.0;
const BODIES: usize = 512;
const WARMUP: usize = 12;
const SAMPLES: usize = 240;
const RAYS: usize = 32;

fn two_dimensions() {
    let mut world = PhysicsWorld2d::new(Vec2::new(0.0, -9.81), DT).unwrap();
    let floor = world
        .insert_body(BodyDesc2d {
            kind: BodyKind::Static,
            position: Vec2::new(0.0, -0.5),
            ..BodyDesc2d::default()
        })
        .unwrap();
    world
        .insert_shape(
            floor,
            Shape2d::Box {
                half_extents: Vec2::new(64.0, 0.5),
            },
            CollisionLayers::ALL,
        )
        .unwrap();

    let mut handles = Vec::with_capacity(BODIES);
    for index in 0..BODIES {
        let column = (index % 32) as f32;
        let row = index / 32;
        let x = (column - 15.5) * 0.82 + (row % 2) as f32 * 0.12;
        let body = world
            .insert_body(BodyDesc2d {
                position: Vec2::new(x, 1.2 + row as f32 * 0.78),
                rotation: (index % 7) as f32 * 0.07,
                ..BodyDesc2d::default()
            })
            .unwrap();
        let shape = if (index + row).is_multiple_of(2) {
            Shape2d::Box {
                half_extents: Vec2::splat(0.32),
            }
        } else {
            Shape2d::Ball { radius: 0.36 }
        };
        world
            .insert_shape(body, shape, CollisionLayers::ALL)
            .unwrap();
        handles.push(body);
    }

    measure(
        "2D",
        world,
        PhysicsWorld2d::step,
        |world| {
            world
                .drain_contact_events()
                .filter(|event| event.kind == ContactKind::Started)
                .count()
        },
        |world| {
            (0..RAYS)
                .filter(|ray| {
                    let origin = Vec2::new((*ray as f32 - 15.5) * 0.82, 20.0);
                    world
                        .raycast(origin, -Vec2::Y, 24.0, u32::MAX)
                        .unwrap()
                        .is_some()
                })
                .count()
        },
        |world| {
            let mut checksum = DefaultHasher::new();
            for body in handles {
                let state = world.body_state(body).unwrap();
                assert!(
                    state.position.is_finite() && state.position.y >= 0.0,
                    "{state:?}"
                );
                assert!(state.linear_velocity.is_finite() && state.rotation.is_finite());
                state
                    .position
                    .to_array()
                    .map(f32::to_bits)
                    .hash(&mut checksum);
                state
                    .linear_velocity
                    .to_array()
                    .map(f32::to_bits)
                    .hash(&mut checksum);
                state.rotation.to_bits().hash(&mut checksum);
            }
            checksum.finish()
        },
    );
}

fn three_dimensions() {
    let mut world = PhysicsWorld3d::new(Vec3::new(0.0, -9.81, 0.0), DT).unwrap();
    let floor = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            position: Vec3::new(0.0, -0.5, 0.0),
            ..BodyDesc3d::default()
        })
        .unwrap();
    world
        .insert_shape(
            floor,
            Shape3d::Box {
                half_extents: Vec3::new(64.0, 0.5, 64.0),
            },
            CollisionLayers::ALL,
        )
        .unwrap();

    let mut handles = Vec::with_capacity(BODIES);
    for index in 0..BODIES {
        let x = (index % 8) as f32;
        let z = ((index / 8) % 8) as f32;
        let layer = index / 64;
        let offset = (layer % 2) as f32 * 0.12;
        let body = world
            .insert_body(BodyDesc3d {
                position: Vec3::new(
                    (x - 3.5) * 0.82 + offset,
                    1.2 + layer as f32 * 0.78,
                    (z - 3.5) * 0.82,
                ),
                rotation: glam::Quat::from_rotation_y((index % 7) as f32 * 0.07),
                ..BodyDesc3d::default()
            })
            .unwrap();
        let shape = if (index + index / 8 + layer).is_multiple_of(2) {
            Shape3d::Box {
                half_extents: Vec3::splat(0.32),
            }
        } else {
            Shape3d::Ball { radius: 0.36 }
        };
        world
            .insert_shape(body, shape, CollisionLayers::ALL)
            .unwrap();
        handles.push(body);
    }

    measure(
        "3D",
        world,
        PhysicsWorld3d::step,
        |world| {
            world
                .drain_contact_events()
                .filter(|event| event.kind == ContactKind::Started)
                .count()
        },
        |world| {
            (0..RAYS)
                .filter(|ray| {
                    let origin = Vec3::new(
                        ((*ray % 8) as f32 - 3.5) * 0.82,
                        20.0,
                        ((*ray / 8) as f32 - 1.5) * 1.64,
                    );
                    world
                        .raycast(origin, -Vec3::Y, 24.0, u32::MAX)
                        .unwrap()
                        .is_some()
                })
                .count()
        },
        |world| {
            let mut checksum = DefaultHasher::new();
            for body in handles {
                let state = world.body_state(body).unwrap();
                assert!(
                    state.position.is_finite() && state.position.y >= 0.0,
                    "{state:?}"
                );
                assert!(state.linear_velocity.is_finite() && state.rotation.is_finite());
                state
                    .position
                    .to_array()
                    .map(f32::to_bits)
                    .hash(&mut checksum);
                state
                    .linear_velocity
                    .to_array()
                    .map(f32::to_bits)
                    .hash(&mut checksum);
                state
                    .rotation
                    .to_array()
                    .map(f32::to_bits)
                    .hash(&mut checksum);
            }
            checksum.finish()
        },
    );
}

fn measure<W>(
    name: &str,
    mut world: W,
    step: fn(&mut W),
    drain: impl Fn(&mut W) -> usize,
    queries: impl Fn(&W) -> usize,
    verify: impl FnOnce(&W) -> u64,
) {
    for _ in 0..WARMUP {
        step(&mut world);
        drain(&mut world);
        black_box(queries(&world));
    }
    let mut step_samples = [Duration::ZERO; SAMPLES];
    let mut ray_samples = [Duration::ZERO; SAMPLES];
    let mut contacts = 0;
    let mut hits = 0;
    for (step_elapsed, ray_elapsed) in step_samples.iter_mut().zip(&mut ray_samples) {
        let start = Instant::now();
        step(black_box(&mut world));
        *step_elapsed = start.elapsed();
        contacts += drain(&mut world);

        let start = Instant::now();
        let result = queries(black_box(&world));
        *ray_elapsed = start.elapsed();
        hits += result;
    }
    assert!(contacts >= BODIES);
    assert_eq!(hits, SAMPLES * RAYS);
    let checksum = verify(&world);
    println!(
        "{name} dynamic={BODIES} static=1 dt={DT:.9}s warmup={WARMUP} samples={SAMPLES} contact_starts={contacts} ray_hits={hits} state={checksum:016x}"
    );
    print_samples("  fixed step", &mut step_samples);
    print_samples(&format!("  {RAYS} rays"), &mut ray_samples);
}

fn print_samples(label: &str, samples: &mut [Duration]) {
    samples.sort_unstable();
    let [p50, p95, p99] = [50, 95, 99].map(|percent| {
        samples[(samples.len() * percent).div_ceil(100) - 1].as_secs_f64() * 1_000.0
    });
    println!("{label}: p50={p50:.3} ms p95={p95:.3} ms p99={p99:.3} ms");
}

fn main() {
    two_dimensions();
    three_dimensions();
}
