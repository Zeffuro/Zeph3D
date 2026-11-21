use std::hint::black_box;
use std::time::{Duration, Instant};

use zeph_ecs::World;

const ENTITIES: usize = 1_000_000;
const WARMUP: usize = 16;
const SAMPLES: usize = 120;
const DT: f32 = 1.0 / 60.0;

struct Transform {
    position: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
}

struct Velocity([f32; 3]);

fn update(world: &mut World) {
    world
        .for_each_read_write::<Velocity, Transform>(|_, velocity, transform| {
            for axis in 0..3 {
                transform.position[axis] += velocity.0[axis] * DT;
            }
        })
        .unwrap();
}

fn percentile(samples: &[Duration], percent: usize) -> f64 {
    samples[(samples.len() * percent).div_ceil(100) - 1].as_secs_f64() * 1_000.0
}

fn main() {
    let mut world = World::new();
    for index in 0..ENTITIES {
        world.spawn((
            Transform {
                position: [index as f32 * 0.001, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            },
            Velocity([1.0, 2.0, 3.0]),
        ));
    }
    for _ in 0..WARMUP {
        update(&mut world);
    }
    let mut samples = [Duration::ZERO; SAMPLES];
    for sample in &mut samples {
        let start = Instant::now();
        update(black_box(&mut world));
        *sample = start.elapsed();
    }
    let mut all = world.query::<Transform>();
    let checksum: f64 = all
        .iter()
        .map(|(_, transform)| {
            f64::from(transform.position[1] + transform.rotation[3] + transform.scale[0])
        })
        .sum();
    assert_eq!(world.len() as usize, ENTITIES);
    let expected = (2.0 + 2.0 * f64::from(DT) * (WARMUP + SAMPLES) as f64) * ENTITIES as f64;
    assert!((checksum - expected).abs() < 10.0);
    samples.sort_unstable();
    println!(
        "transform + velocity, {ENTITIES} entities, {SAMPLES} samples: p50={:.3} ms p95={:.3} ms p99={:.3} ms",
        percentile(&samples, 50),
        percentile(&samples, 95),
        percentile(&samples, 99),
    );
}
