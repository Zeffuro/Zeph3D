use std::{env, hint::black_box, path::Path, time::Instant};

use anyhow::{Result, ensure};
use zeph_asset::{AssetId, MeshVertex, SkinPose, SkinTangentFrame, load_skin};

const ACTORS: usize = 128;
const WARMUP: usize = 30;
const SAMPLES: usize = 120;

fn main() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets");
    let mut args = env::args().skip(1).filter(|argument| argument != "--bench");
    let id = args.next().unwrap_or_else(|| "anim/signal-arm".into());
    let mode = args.next();
    ensure!(
        mode.as_deref()
            .is_none_or(|value| value == "--tangent-frames")
            && args.next().is_none(),
        "usage: skin [asset-id] [--tangent-frames]"
    );
    let id = AssetId::parse(&id)?;
    let asset = load_skin(&path, &id)?;
    ensure!(
        asset.clips().len() >= 2,
        "benchmark requires the two showcase clips"
    );
    let mut poses: Vec<_> = (0..ACTORS).map(|_| SkinPose::default()).collect();
    let mut vertices: Vec<Vec<MeshVertex>> = (0..ACTORS)
        .map(|_| Vec::with_capacity(asset.vertices().len()))
        .collect();
    let mut frames: Option<Vec<Vec<SkinTangentFrame>>> = mode.map(|_| {
        (0..ACTORS)
            .map(|_| Vec::with_capacity(asset.vertices().len()))
            .collect()
    });
    let mut sampling = Vec::with_capacity(SAMPLES);
    let mut skinning = Vec::with_capacity(SAMPLES);

    for frame in 0..WARMUP + SAMPLES {
        let frame_time = frame as f32 / 60.0;
        let start = Instant::now();
        for (index, pose) in poses.iter_mut().enumerate() {
            let time = frame_time + index as f32 * 0.015;
            asset.sample_blended_pose((0, time), (1, time), 0.14, true, pose)?;
        }
        let sample_ns = start.elapsed().as_nanos();
        let start = Instant::now();
        if let Some(frames) = &mut frames {
            for ((pose, output), basis) in poses.iter().zip(&mut vertices).zip(frames) {
                asset.skin_vertices_with_tangent_frames(pose, output, basis)?;
            }
        } else {
            for (pose, output) in poses.iter().zip(&mut vertices) {
                asset.skin_vertices(pose, output)?;
            }
        }
        let skin_ns = start.elapsed().as_nanos();
        black_box(&vertices);
        black_box(&frames);
        if frame >= WARMUP {
            sampling.push(sample_ns);
            skinning.push(skin_ns);
        }
    }
    let mut checksum = blake3::Hasher::new();
    for vertex in vertices.iter().flatten() {
        for component in vertex.position.into_iter().chain(vertex.normal) {
            ensure!(component.is_finite(), "non-finite deformed vertex");
            checksum.update(&component.to_bits().to_le_bytes());
        }
    }
    println!(
        "{id}: {ACTORS} actors, {} joints and {} vertices each, {WARMUP} warmup and {SAMPLES} measured steps",
        asset.joints().len(),
        asset.vertices().len()
    );
    print_percentiles("Sample two blended clips", sampling);
    let label = if frames.is_some() {
        "Deform positions, normals and tangent frames"
    } else {
        "Deform positions and normals"
    };
    print_percentiles(label, skinning);
    println!("Final pose checksum {}", checksum.finalize());
    Ok(())
}

fn print_percentiles(label: &str, mut values: Vec<u128>) {
    values.sort_unstable();
    let percentile = |p: usize| values[(p * values.len()).div_ceil(100) - 1] as f64 / 1e6;
    println!(
        "{label} | p50 {:.3} ms | p95 {:.3} ms | p99 {:.3} ms",
        percentile(50),
        percentile(95),
        percentile(99)
    );
}
