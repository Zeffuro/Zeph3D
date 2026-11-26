use std::{collections::BTreeSet, path::Path};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    args::{AntiAliasing, Backend, Config, Effects, Mode, WindowMode},
    inputs::Inputs,
    machine::Machine,
};

mod compare;
mod scopes;
pub(crate) use compare::compare;
use scopes::{SampleDetails, ScopeDetails, StageSummary};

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
    window_mode: Option<WindowMode>,
    #[serde(default)]
    anti_aliasing: AntiAliasing,
    gpu_scope: Option<String>,
    gpu_driver: Option<String>,
    build: Option<TimingBuild>,
    backend: Option<Backend>,
    graphics_api: Option<String>,
    graphics_features: Option<BTreeSet<String>>,
    scene: Option<String>,
    warmup_frames: Option<u32>,
    measured_frames: Option<usize>,
    adapter: String,
    width: u32,
    height: u32,
    #[serde(flatten)]
    scopes: ScopeDetails,
    samples: Vec<Sample>,
}

#[derive(Deserialize, Serialize)]
struct Sample {
    cpu_ns: u64,
    gpu_ns: f64,
    #[serde(flatten)]
    details: SampleDetails,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Receipt {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    player_git_revision: Option<String>,
    workload: Workload,
    machine: Machine,
    inputs: Inputs,
    timings: Timings,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct Workload {
    scene: String,
    backend: Backend,
    #[serde(skip_serializing_if = "Option::is_none")]
    graphics_api: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    graphics_features: Option<BTreeSet<String>>,
    adapter: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_driver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    build: Option<PlayerBuild>,
    #[serde(default)]
    mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_mode: Option<WindowMode>,
    #[serde(default)]
    anti_aliasing: AntiAliasing,
    width: u32,
    height: u32,
    #[serde(flatten)]
    effects: Effects,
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

#[derive(Deserialize)]
struct TimingBuild {
    #[serde(flatten)]
    toolchain: PlayerBuild,
    git_revision: Option<String>,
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
    #[serde(flatten)]
    scopes: ScopeDetails,
    #[serde(flatten)]
    stage_summary: StageSummary,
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
        validate_window_mode(timing.mode, timing.window_mode)?;
        if let Some(requested) = config.window_mode {
            ensure!(
                timing.window_mode == Some(requested),
                "player reported window mode {}, expected {}",
                timing.window_mode.map_or("unknown", WindowMode::as_str),
                requested.as_str()
            );
        }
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
        ensure!(
            config
                .size
                .is_none_or(|size| size == (timing.width, timing.height)),
            "player reported unexpected render dimensions {}x{}",
            timing.width,
            timing.height
        );
        ensure!(
            timing
                .backend
                .is_none_or(|backend| backend == config.backend)
                && timing
                    .scene
                    .as_ref()
                    .is_none_or(|scene| *scene == config.scene),
            "player reported an unexpected backend or scene"
        );
        let (build, player_git_revision) = timing.build.map_or((None, None), |build| {
            (Some(build.toolchain), build.git_revision)
        });
        validate_player_metadata(timing.gpu_driver.as_deref(), build.as_ref())?;
        validate_graphics_metadata(
            timing.graphics_api.as_deref(),
            timing.graphics_features.as_ref(),
        )?;
        ensure!(
            timing.samples.len() == config.total_frames as usize,
            "player reported {} timing rows, expected {} {} frames",
            timing.samples.len(),
            config.total_frames,
            config.mode.as_str()
        );
        ensure!(
            timing
                .warmup_frames
                .is_none_or(|frames| frames == config.warmup_frames)
                && timing
                    .measured_frames
                    .is_none_or(|frames| frames == config.sample_frames.get() as usize),
            "player reported unexpected warmup or measured frame counts"
        );
        for (index, sample) in timing.samples.iter().enumerate() {
            ensure!(
                sample.gpu_ns.is_finite() && sample.gpu_ns >= 0.0,
                "invalid GPU time at {} frame {}",
                config.mode.as_str(),
                index + 1
            );
        }
        timing.scopes.validate(&timing.samples, 0)?;
        let warmup_cpu_wall_sum_ns = timing
            .samples
            .drain(..config.warmup_frames as usize)
            .map(|sample| u128::from(sample.cpu_ns))
            .sum();
        let cpu_ns =
            Distribution::from_samples(timing.samples.iter().map(|sample| sample.cpu_ns as f64));
        let gpu_ns = Distribution::from_samples(timing.samples.iter().map(|sample| sample.gpu_ns));
        let stage_summary = timing.scopes.summarize(&timing.samples);

        Ok(Self {
            version: VERSION,
            player_git_revision,
            workload: Workload {
                scene: config.scene.clone(),
                backend: config.backend,
                graphics_api: timing.graphics_api,
                graphics_features: timing.graphics_features,
                adapter: timing.adapter,
                gpu_driver: timing.gpu_driver,
                build,
                mode: config.mode,
                window_mode: timing.window_mode,
                anti_aliasing: timing.anti_aliasing,
                width: timing.width,
                height: timing.height,
                effects: config.effects,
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
                scopes: timing.scopes,
                stage_summary,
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

fn validate_window_mode(mode: Mode, window_mode: Option<WindowMode>) -> Result<()> {
    ensure!(
        mode != Mode::Headless || window_mode.is_none(),
        "headless timings cannot report a window mode"
    );
    Ok(())
}

fn validate_graphics_metadata(
    api: Option<&str>,
    features: Option<&BTreeSet<String>>,
) -> Result<()> {
    ensure!(
        api.is_none_or(|api| !api.trim().is_empty())
            && features
                .is_none_or(|features| features.iter().all(|feature| !feature.trim().is_empty())),
        "invalid benchmark graphics metadata"
    );
    Ok(())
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
