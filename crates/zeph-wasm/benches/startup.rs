use std::{hint::black_box, time::Instant};

use anyhow::{Result, ensure};
use zeph_wasm::{Actor, Capabilities, PluginEngine};

const BYTES: &[u8] = include_bytes!("../../../projects/showcase/assets/plugin/shuttle.wasm");
const CAPS: Capabilities = Capabilities {
    read_positions: false,
    move_actors: true,
};
const ACTORS: [Actor; 3] = [actor(1), actor(2), actor(3)];

const fn actor(id: u32) -> Actor {
    Actor {
        id,
        position: [0.; 3],
        movable: true,
    }
}

fn main() -> Result<()> {
    let engine = PluginEngine::new()?;
    let module = engine.compile(BYTES)?;
    let mut plugin = module.instantiate(CAPS)?;
    let commands = plugin.step(30, &ACTORS)?;
    ensure!(commands.len() == 3 && commands[1].position[0] == 1.875);

    println!(
        "shuttle.wasm ({} bytes), {} {}",
        BYTES.len(),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    measure("fresh engine and compile", 10, 100, 1, || {
        PluginEngine::new()?.compile(black_box(BYTES))
    })?;
    measure("compile on reused engine", 10, 100, 1, || {
        engine.compile(black_box(BYTES))
    })?;
    measure("instantiate compiled module", 30, 500, 1, || {
        module.instantiate(black_box(CAPS))
    })?;
    let mut tick = 30;
    let updates_per_sample = 64;
    measure(
        "fixed update, three actors",
        30,
        500,
        updates_per_sample,
        || {
            for _ in 0..updates_per_sample {
                tick += 1;
                black_box(plugin.step(tick, black_box(&ACTORS))?[1]);
            }
            Ok(())
        },
    )?;
    Ok(())
}

fn measure<T>(
    label: &str,
    warmups: usize,
    samples: usize,
    operations_per_sample: usize,
    mut operation: impl FnMut() -> Result<T>,
) -> Result<()> {
    for _ in 0..warmups {
        black_box(operation()?);
    }
    let mut times = Vec::with_capacity(samples);
    for _ in 0..samples {
        let start = Instant::now();
        let result = black_box(operation()?);
        times.push(start.elapsed());
        drop(result);
    }
    times.sort_unstable();
    let percentile = |p: usize| {
        times[(p * samples).div_ceil(100) - 1].as_secs_f64() * 1_000_000.
            / operations_per_sample as f64
    };
    println!(
        "{label}: {warmups} warmups, {samples} samples, {operations_per_sample} per sample, p50 {:.3} us, p95 {:.3} us, p99 {:.3} us",
        percentile(50),
        percentile(95),
        percentile(99)
    );
    Ok(())
}
