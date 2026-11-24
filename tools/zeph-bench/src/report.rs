use std::path::Path;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    args::{AntiAliasing, Backend, Config, Mode},
    inputs::Inputs,
    machine::Machine,
};

mod compare;
pub(crate) use compare::compare;

const VERSION: u32 = 1;
const QUANTILE_METHOD: &str = "nearest_rank";
const LEGACY_GPU_SCOPE: &str = "GPU timestamp interval for the draw pass only";
const FRAME_GPU_SCOPE: &str = "Sum of recorded GPU frame pass intervals";
const TEMPORAL_GPU_SCOPE: &str = "GPU interval across temporal frame commands";

fn cpu_scope(mode: Mode) -> &'static str {
    match mode {
        Mode::Presented => "Player wall time per presented frame, including GPU waits",
        Mode::Headless => {
            "Player wall time per headless frame, including GPU timestamp query completion"
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PlayerTiming {
    version: u32,
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    anti_aliasing: AntiAliasing,
    gpu_scope: Option<String>,
    gpu_driver: Option<String>,
    build: Option<PlayerBuild>,
    adapter: String,
    width: u32,
    height: u32,
    samples: Vec<Sample>,
}

#[derive(Deserialize, Serialize)]
struct Sample {
    cpu_ns: u64,
    gpu_ns: f64,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Receipt {
    version: u32,
    workload: Workload,
    machine: Machine,
    inputs: Inputs,
    timings: Timings,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct Workload {
    scene: String,
    backend: Backend,
    adapter: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_driver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    build: Option<PlayerBuild>,
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    anti_aliasing: AntiAliasing,
    width: u32,
    height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    presented_frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    headless_frames: Option<u32>,
    warmup_frames: u32,
    sample_frames: u32,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct PlayerBuild {
    profile: String,
    rustc: String,
    tracy: bool,
}

fn validate_player_metadata(driver: Option<&str>, build: Option<&PlayerBuild>) -> Result<()> {
    ensure!(
        driver.is_none_or(|value| !value.trim().is_empty()),
        "invalid benchmark GPU driver metadata"
    );
    ensure!(
        build
            .is_none_or(|value| !value.profile.trim().is_empty() && !value.rustc.trim().is_empty()),
        "invalid benchmark player build metadata"
    );
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct Timings {
    quantile_method: String,
    cpu_scope: String,
    gpu_scope: String,
    warmup_cpu_wall_sum_ns: u128,
    cpu_ns: Distribution,
    gpu_ns: Distribution,
    samples: Vec<Sample>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Distribution {
    mean: f64,
    population_stddev: f64,
    min: f64,
    p50: f64,
    p95: f64,
    p99: f64,
    max: f64,
}

impl Receipt {
    pub(crate) fn new(
        config: &Config,
        mut timing: PlayerTiming,
        machine: Machine,
        inputs: Inputs,
    ) -> Result<Self> {
        ensure!(
            timing.version == VERSION,
            "unsupported player timing version {}",
            timing.version
        );
        ensure!(
            timing.mode == config.mode,
            "player reported {} timings, expected {}",
            timing.mode.as_str(),
            config.mode.as_str()
        );
        ensure!(
            timing.anti_aliasing == config.anti_aliasing,
            "player reported AA {}, expected {}",
            timing.anti_aliasing.as_str(),
            config.anti_aliasing.as_str()
        );
        let gpu_scope = timing.gpu_scope.take().unwrap_or_else(|| {
            match timing.mode {
                Mode::Presented => LEGACY_GPU_SCOPE,
                Mode::Headless => FRAME_GPU_SCOPE,
            }
            .to_owned()
        });
        ensure!(
            valid_gpu_scope(timing.mode, timing.anti_aliasing, &gpu_scope),
            "unsupported player GPU timing scope {gpu_scope:?}"
        );
        ensure!(
            timing.width > 0 && timing.height > 0 && !timing.adapter.trim().is_empty(),
            "player timing must include an adapter and positive dimensions"
        );
        validate_player_metadata(timing.gpu_driver.as_deref(), timing.build.as_ref())?;
        ensure!(
            timing.samples.len() == config.total_frames as usize,
            "player reported {} timing rows, expected {} {} frames",
            timing.samples.len(),
            config.total_frames,
            config.mode.as_str()
        );
        for (index, sample) in timing.samples.iter().enumerate() {
            ensure!(
                sample.gpu_ns.is_finite() && sample.gpu_ns >= 0.0,
                "invalid GPU time at {} frame {}",
                config.mode.as_str(),
                index + 1
            );
        }
        let warmup_cpu_wall_sum_ns = timing
            .samples
            .drain(..config.warmup_frames as usize)
            .map(|sample| u128::from(sample.cpu_ns))
            .sum();
        let cpu_ns =
            Distribution::from_samples(timing.samples.iter().map(|sample| sample.cpu_ns as f64));
        let gpu_ns = Distribution::from_samples(timing.samples.iter().map(|sample| sample.gpu_ns));

        Ok(Self {
            version: VERSION,
            workload: Workload {
                scene: config.scene.clone(),
                backend: config.backend,
                adapter: timing.adapter,
                gpu_driver: timing.gpu_driver,
                build: timing.build,
                mode: config.mode,
                anti_aliasing: timing.anti_aliasing,
                width: timing.width,
                height: timing.height,
                presented_frames: (config.mode == Mode::Presented).then_some(config.total_frames),
                headless_frames: (config.mode == Mode::Headless).then_some(config.total_frames),
                warmup_frames: config.warmup_frames,
                sample_frames: config.sample_frames.get(),
            },
            machine,
            inputs,
            timings: Timings {
                quantile_method: QUANTILE_METHOD.to_owned(),
                cpu_scope: cpu_scope(config.mode).to_owned(),
                gpu_scope,
                warmup_cpu_wall_sum_ns,
                cpu_ns,
                gpu_ns,
                samples: timing.samples,
            },
        })
    }

    pub(crate) fn print_summary(&self, output: &Path) {
        println!(
            "{} on {} ({}) | {}x{} | {} | AA {} | {} measured frames after {} warmup frames",
            self.workload.scene,
            self.workload.backend.as_str(),
            self.workload.adapter,
            self.workload.width,
            self.workload.height,
            self.workload.mode.as_str(),
            self.workload.anti_aliasing.as_str(),
            self.workload.sample_frames,
            self.workload.warmup_frames
        );
        self.timings.cpu_ns.print(&self.timings.cpu_scope);
        self.timings.gpu_ns.print(&self.timings.gpu_scope);
        println!("Receipt {}", output.display());
    }
}

fn valid_gpu_scope(mode: Mode, aa: AntiAliasing, scope: &str) -> bool {
    if aa == AntiAliasing::Taa {
        scope == TEMPORAL_GPU_SCOPE
    } else {
        scope == FRAME_GPU_SCOPE || (mode == Mode::Presented && scope == LEGACY_GPU_SCOPE)
    }
}

impl Distribution {
    pub(crate) fn from_samples(values: impl Iterator<Item = f64>) -> Self {
        let mut values: Vec<_> = values.collect();
        values.sort_unstable_by(f64::total_cmp);
        let max = values[values.len() - 1];
        let (mean, population_stddev) = if max == 0.0 {
            (0.0, 0.0)
        } else {
            let count = values.len() as f64;
            let mean_scaled = values.iter().map(|value| value / max).sum::<f64>() / count;
            let variance_scaled = values
                .iter()
                .map(|value| (value / max - mean_scaled).powi(2))
                .sum::<f64>()
                / count;
            (mean_scaled * max, variance_scaled.sqrt() * max)
        };
        let percentile = |percentage: u64| {
            let rank = (values.len() as u64 * percentage).div_ceil(100) as usize;
            values[rank - 1]
        };
        Self {
            mean,
            population_stddev,
            min: values[0],
            p50: percentile(50),
            p95: percentile(95),
            p99: percentile(99),
            max,
        }
    }

    pub(crate) fn print(&self, label: &str) {
        const NS_PER_MS: f64 = 1_000_000.0;
        println!(
            "{label} | p50 {:.3} ms | p95 {:.3} ms | p99 {:.3} ms | max {:.3} ms",
            self.p50 / NS_PER_MS,
            self.p95 / NS_PER_MS,
            self.p99 / NS_PER_MS,
            self.max / NS_PER_MS
        );
    }
}
