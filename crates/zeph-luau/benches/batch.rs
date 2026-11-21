use std::{hint::black_box, time::Instant};

use zeph_luau::{Actor, Capabilities, Command, Script};

const ACTORS: usize = 128;
const WARMUP: usize = 40;
const SAMPLES: usize = 300;
const SOURCE: &str = r#"
return function(tick, actors)
    local commands = {}
    for i, actor in ipairs(actors) do
        local id = actor[1]
        commands[i] = {id, actor[2], math.sin(tick * 0.02 + id * 0.03), actor[4]}
    end
    return commands
end
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let caps = Capabilities {
        read_positions: true,
        move_actors: true,
    };
    let actors: Vec<_> = (1..=ACTORS as u32)
        .map(|id| Actor {
            id,
            position: [id as f32 * 0.25, 0.0, -0.5],
            movable: true,
        })
        .collect();
    let mut batch = Script::new("bench", SOURCE, caps)?;
    let mut single = Script::new("bench", SOURCE, caps)?;
    let mut batch_samples = Vec::with_capacity(SAMPLES);
    let mut single_samples = Vec::with_capacity(SAMPLES);
    let mut native_samples = Vec::with_capacity(SAMPLES);
    let mut batched = Vec::with_capacity(ACTORS);
    let mut separate = Vec::with_capacity(ACTORS);
    let mut rust = Vec::with_capacity(ACTORS);
    let mut checksum = 0.0;
    for sample in 0..WARMUP + SAMPLES {
        let tick = sample as u64;
        let mut one_batch = || measure(&mut batch, tick, &actors, &mut batched, false);
        let mut per_actor = || measure(&mut single, tick, &actors, &mut separate, true);
        let (batch_time, single_time) = if sample % 2 == 0 {
            (one_batch()?, per_actor()?)
        } else {
            let single_time = per_actor()?;
            (one_batch()?, single_time)
        };
        rust.clear();
        let started = Instant::now();
        rust.extend(actors.iter().map(|actor| Command {
            id: actor.id,
            position: [
                actor.position[0],
                (tick as f64 * 0.02 + f64::from(actor.id) * 0.03).sin() as f32,
                actor.position[2],
            ],
        }));
        let native_time = started.elapsed().as_secs_f64() * 1e6;
        assert_eq!(batched.len(), ACTORS);
        assert_eq!(batched, separate);
        for (lua, native) in batched.iter().zip(black_box(&rust)) {
            assert_eq!(lua.id, native.id);
            assert!(
                lua.position
                    .iter()
                    .zip(native.position)
                    .all(|(&x, y)| (x - y).abs() < 1e-6)
            );
        }
        checksum += batched
            .iter()
            .map(|command| f64::from(command.position[1]))
            .sum::<f64>();
        if sample >= WARMUP {
            batch_samples.push(batch_time);
            single_samples.push(single_time);
            native_samples.push(native_time);
        }
    }
    println!(
        "{ACTORS} actors, {WARMUP} warmups, {SAMPLES} measured samples, JIT feature {}",
        cfg!(feature = "jit")
    );
    #[cfg(feature = "jit")]
    println!("Native code generation supported: {}", unsafe {
        mlua::ffi::luau_codegen_supported() != 0
    });
    print("One batched call", &mut batch_samples);
    print("One call per actor", &mut single_samples);
    print("Rust arithmetic", &mut native_samples);
    println!("Trajectory checksum {:.9}", black_box(checksum));
    Ok(())
}

fn measure(
    vm: &mut Script,
    tick: u64,
    actors: &[Actor],
    output: &mut Vec<Command>,
    per_actor: bool,
) -> Result<f64, zeph_luau::Error> {
    output.clear();
    let started = Instant::now();
    if per_actor {
        for actor in actors {
            output.extend_from_slice(black_box(vm.step(tick, std::slice::from_ref(actor))?));
        }
    } else {
        output.extend_from_slice(black_box(vm.step(tick, actors)?));
    }
    Ok(started.elapsed().as_secs_f64() * 1e6)
}

fn print(label: &str, samples: &mut [f64]) {
    samples.sort_unstable_by(f64::total_cmp);
    let percentile = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1];
    println!(
        "{label} | p50 {:.3} us | p95 {:.3} us | p99 {:.3} us",
        percentile(50),
        percentile(95),
        percentile(99)
    );
}
