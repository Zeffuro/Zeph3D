use std::{ffi::OsString, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use zeph_rhi::render_bench::{SHADER, Sample, UNIFORM_SIZE, UNIFORM_STRIDE, Workload};

use crate::{
    args::Backend, inputs, machine, receipt_directory, report::Distribution, write_receipt,
};

const SCOPES: Stages<&str> = Stages {
    pipeline: "Create one graphics pipeline from a prepared shader module and pipeline layout",
    bindings: "Create and populate one uniform binding per draw from an existing buffer",
    recording: "Begin a command buffer, record one clear pass and all scissor, bind and draw commands, and finish recording",
};

pub(crate) struct Config {
    backend: Backend,
    output: PathBuf,
    workload: Workload,
    warmup: u32,
    samples: u32,
    validation: bool,
}

impl Config {
    pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut backend = None;
        let mut output = None;
        let mut draws = 1_000;
        let mut warmup = 12;
        let mut samples = 40;
        let mut validation = false;
        while let Some(flag) = args.next() {
            let mut value = || {
                args.next()
                    .with_context(|| format!("missing value for {flag:?}"))
            };
            match flag.to_str() {
                Some("--backend") => backend = Some(Backend::parse(&value()?)?),
                Some("--output") => output = Some(PathBuf::from(value()?)),
                Some("--draws") => draws = number(value()?, "--draws")?,
                Some("--warmup") => warmup = number(value()?, "--warmup")?,
                Some("--samples") => samples = number(value()?, "--samples")?,
                Some("--validation") => validation = true,
                Some("--help" | "-h") => return Ok(None),
                _ => bail!("unknown argument {flag:?}. See render --help."),
            }
        }
        ensure!(
            samples > 0 && u64::from(warmup) + u64::from(samples) <= 100_000,
            "render benchmark requires at least one sample and at most 100,000 total iterations"
        );
        Ok(Some(Self {
            backend: backend.context("--backend is required")?,
            output: output.context("--output is required")?,
            workload: Workload::new(draws)?,
            warmup,
            samples,
            validation,
        }))
    }
}

fn number(value: OsString, flag: &str) -> Result<u32> {
    value
        .to_str()
        .and_then(|value| value.parse().ok())
        .with_context(|| format!("{flag} expects a nonnegative integer"))
}

#[derive(Serialize)]
struct Stages<T> {
    pipeline: T,
    bindings: T,
    recording: T,
}

impl From<Sample> for Stages<u64> {
    fn from(sample: Sample) -> Self {
        Self {
            pipeline: sample.pipeline_ns,
            bindings: sample.bindings_ns,
            recording: sample.recording_ns,
        }
    }
}

#[derive(Serialize)]
struct Receipt<'a> {
    workload: &'static str,
    version: u32,
    scopes: Stages<&'static str>,
    quantile_method: &'static str,
    backend: Backend,
    adapter: &'a str,
    driver: &'a str,
    validation: bool,
    debug_assertions: bool,
    machine: machine::Machine,
    executable_blake3: String,
    wgsl_blake3: String,
    width: u32,
    height: u32,
    draws_per_sample: u32,
    uniform_bytes_per_binding: u64,
    uniform_stride: u64,
    warmup: u32,
    verified: [Verification; 2],
    samples_ns: Vec<Stages<u64>>,
    distributions_ns: Stages<Distribution>,
}

#[derive(Serialize)]
struct Verification {
    rotation: u32,
    pixels: u32,
    rgba8_blake3: String,
}

impl Verification {
    fn new(workload: Workload, rotation: u32, pixels: Option<Vec<u8>>) -> Result<Self> {
        let pixels = pixels.context("render benchmark is missing a verification image")?;
        workload.verify(&pixels, rotation)?;
        Ok(Self {
            rotation,
            pixels: (pixels.len() / 4) as u32,
            rgba8_blake3: blake3::hash(&pixels).to_hex().to_string(),
        })
    }
}

pub(crate) fn run(config: Config) -> Result<()> {
    let parent = receipt_directory(&config.output)?;
    let executable = std::env::current_exe().context("find render benchmark executable")?;
    let executable_blake3 = inputs::hash_file(&executable)?;
    let machine = machine::collect();
    let workload = config.workload;
    let mut target = Target::new(config.backend, workload, config.validation)?;
    let (_, first) = target.sample(0, true)?;
    let first = Verification::new(workload, 0, first)?;
    let mut samples = Vec::with_capacity(config.samples as usize);
    let total = config.warmup + config.samples;
    let mut final_check = None;
    for iteration in 0..total {
        let rotation = if workload.draws() == 1 {
            0
        } else {
            1 + iteration % (workload.draws() - 1)
        };
        let (sample, pixels) = target.sample(rotation, iteration + 1 == total)?;
        if iteration >= config.warmup {
            samples.push(Stages::from(sample));
        }
        if iteration + 1 == total {
            final_check = Some(Verification::new(workload, rotation, pixels)?);
        }
    }
    let distributions = Stages {
        pipeline: Distribution::from_samples(samples.iter().map(|sample| sample.pipeline as f64)),
        bindings: Distribution::from_samples(samples.iter().map(|sample| sample.bindings as f64)),
        recording: Distribution::from_samples(samples.iter().map(|sample| sample.recording as f64)),
    };
    let (adapter, driver) = target.adapter();
    let extent = workload.extent();
    let receipt = Receipt {
        workload: "scissored_uniform_triangles",
        version: 1,
        scopes: SCOPES,
        quantile_method: "nearest_rank",
        backend: config.backend,
        adapter,
        driver,
        validation: config.validation,
        debug_assertions: cfg!(debug_assertions),
        machine,
        executable_blake3,
        wgsl_blake3: blake3::hash(SHADER.as_bytes()).to_hex().to_string(),
        width: extent.width,
        height: extent.height,
        draws_per_sample: workload.draws(),
        uniform_bytes_per_binding: UNIFORM_SIZE,
        uniform_stride: UNIFORM_STRIDE,
        warmup: config.warmup,
        verified: [
            first,
            final_check.context("missing last render benchmark sample")?,
        ],
        samples_ns: samples,
        distributions_ns: distributions,
    };
    write_receipt(&receipt, &config.output, parent)?;
    println!(
        "{} on {adapter} | {} draws, {} measured samples after {} warmup iterations",
        config.backend.as_str(),
        workload.draws(),
        config.samples,
        config.warmup
    );
    println!(
        "Verified all {} pixels before and after timing",
        extent.width * extent.height
    );
    receipt.distributions_ns.pipeline.print("Pipeline creation");
    receipt.distributions_ns.bindings.print("Uniform bindings");
    receipt
        .distributions_ns
        .recording
        .print("Command recording");
    println!("Receipt {}", config.output.display());
    Ok(())
}

enum Target {
    Wgpu(Box<zeph_rhi_wgpu::render_bench::WgpuRenderBench>),
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Vulkan(Box<zeph_rhi_vulkan::render_bench::VulkanRenderBench>),
}

impl Target {
    fn new(backend: Backend, workload: Workload, validation: bool) -> Result<Self> {
        match backend {
            Backend::Wgpu => Ok(Self::Wgpu(Box::new(
                zeph_rhi_wgpu::render_bench::WgpuRenderBench::new(workload, validation)?,
            ))),
            Backend::Vulkan => {
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                {
                    Ok(Self::Vulkan(Box::new(
                        zeph_rhi_vulkan::render_bench::VulkanRenderBench::new(
                            workload, validation,
                        )?,
                    )))
                }
                #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                bail!("native Vulkan render benchmarking is unavailable on this platform")
            }
        }
    }

    fn adapter(&self) -> (&str, &str) {
        match self {
            Self::Wgpu(target) => target.adapter(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Self::Vulkan(target) => target.adapter(),
        }
    }

    fn sample(&mut self, rotation: u32, verify: bool) -> Result<(Sample, Option<Vec<u8>>)> {
        match self {
            Self::Wgpu(target) => target.sample(rotation, verify),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Self::Vulkan(target) => target.sample(rotation, verify),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_arguments_bound_draw_counts_and_iterations() -> Result<()> {
        let parse = |values: &[&str]| {
            Config::parse(
                ["--backend", "wgpu", "--output", "render.json"]
                    .into_iter()
                    .chain(values.iter().copied())
                    .map(OsString::from),
            )
        };
        assert_eq!(
            parse(&["--draws", "100000"])?.unwrap().workload.draws(),
            100_000
        );
        assert!(parse(&["--draws", "100001"]).is_err());
        assert!(parse(&["--draws", "0"]).is_err());
        assert!(parse(&["--samples", "0"]).is_err());
        assert!(parse(&["--warmup", "4294967295"]).is_err());
        Ok(())
    }
}
