use std::{hint::black_box, time::Instant};

use anyhow::{Result, ensure};
use zeph_rhi::{Extent, Options, VisibilityFrame, VisibilityInstance, VisibilityView};
use zeph_rhi_wgpu::WgpuOffscreen;

const WARMUPS: usize = 12;
const SAMPLES: usize = 60;

fn main() -> Result<()> {
    let extent = Extent {
        width: 32,
        height: 32,
    };
    let gpu = WgpuOffscreen::new_with_options(
        extent,
        Options {
            gpu_timing: true,
            validation: false,
            ..Default::default()
        },
    )?;
    let view = VisibilityView::new([
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ])?;
    let instances = instances();
    println!(
        "{}; {} {}; {WARMUPS} warmups, {SAMPLES} measured; same AABBs and frustum",
        gpu.adapter_name(),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("instances,visible,stage,p50_ms,p95_ms,p99_ms");
    for count in [10_000, 100_000, 1_000_000] {
        let batch = VisibilityFrame {
            view,
            instances: &instances[..count],
        };
        let mut ids = Vec::with_capacity(count);
        let mut host_times = Vec::with_capacity(SAMPLES);
        for sample in 0..WARMUPS + SAMPLES {
            let start = Instant::now();
            view.select(black_box(batch.instances), &mut ids);
            black_box(&ids);
            if sample >= WARMUPS {
                host_times.push(start.elapsed().as_secs_f64() * 1e9);
            }
        }
        let result = gpu.measure_visibility(batch, WARMUPS, SAMPLES)?;
        ensure!(
            ids == result.visible_ids,
            "CPU/GPU visible sets differ for {count} instances"
        );
        ensure!(!ids.is_empty() && ids.len() < count);
        for (stage, times) in [
            ("cpu_scan", host_times),
            ("gpu_compute", result.compute_ns),
            ("gpu_submit_wait", result.completion_ns),
        ] {
            let [p50, p95, p99] = percentiles_ms(times);
            println!("{count},{},{stage},{p50:.6},{p95:.6},{p99:.6}", ids.len());
        }
    }
    Ok(())
}

fn instances() -> Vec<VisibilityInstance> {
    let mut state = 0x7f21_5e43_u32;
    let mut axis = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((state >> 20) as f32 - 2048.) / 1024.
    };
    (0..1_000_000)
        .map(|id| VisibilityInstance {
            center_half_size: [axis(), axis(), axis(), (1 + id % 64) as f32 / 1024.],
            color: [1.; 4],
        })
        .collect()
}

fn percentiles_ms(mut values: Vec<f64>) -> [f64; 3] {
    values.sort_unstable_by(f64::total_cmp);
    [50, 95, 99].map(|p| values[(p * values.len()).div_ceil(100) - 1] / 1e6)
}
