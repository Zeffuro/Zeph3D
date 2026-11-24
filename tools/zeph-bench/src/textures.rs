use std::{ffi::OsString, path::PathBuf, time::Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use zeph_rhi::{Extent, Frame, TextureFormat, TextureHandle, TextureUpload};

use crate::{
    args::Backend, inputs, machine, receipt_directory, report::Distribution, write_receipt,
};

mod probe;

const FORMAT: TextureFormat = TextureFormat::Rgba8Srgb;
const SCOPE: &str = "Wall time for creating fresh sampled textures, staging their mips, submitting and waiting for upload completion";

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Strategy {
    Batch,
    Single,
}

pub(crate) struct Config {
    backend: Backend,
    output: PathBuf,
    workload: Workload,
    strategy: Strategy,
    warmup: u32,
    samples: u32,
    validation: bool,
}

impl Config {
    pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut backend = None;
        let mut output = None;
        let mut extent = Extent {
            width: 257,
            height: 129,
        };
        let mut count = 16;
        let mut strategy = Strategy::Batch;
        let mut warmup = 30;
        let mut samples = 120;
        let mut validation = false;
        while let Some(flag) = args.next() {
            let mut value = || {
                args.next()
                    .with_context(|| format!("missing value for {flag:?}"))
            };
            match flag.to_str() {
                Some("--backend") => backend = Some(Backend::parse(&value()?)?),
                Some("--output") => output = Some(PathBuf::from(value()?)),
                Some("--width") => extent.width = number(value()?, "--width")?,
                Some("--height") => extent.height = number(value()?, "--height")?,
                Some("--textures") => count = number(value()?, "--textures")?,
                Some("--strategy") => {
                    strategy = match value()?.to_str() {
                        Some("batch") => Strategy::Batch,
                        Some("single") => Strategy::Single,
                        _ => bail!("--strategy expects batch or single"),
                    };
                }
                Some("--warmup") => warmup = number(value()?, "--warmup")?,
                Some("--samples") => samples = number(value()?, "--samples")?,
                Some("--validation") => validation = true,
                Some("--help" | "-h") => return Ok(None),
                _ => bail!("unknown argument {flag:?}. See textures --help."),
            }
        }
        ensure!(
            samples > 0 && u64::from(warmup) + u64::from(samples) <= 100_000,
            "texture benchmark requires at least one sample and at most 100,000 total iterations"
        );
        Ok(Some(Self {
            backend: backend.context("--backend is required")?,
            output: output.context("--output is required")?,
            workload: Workload::new(extent, count)?,
            strategy,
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

struct Workload {
    dimensions: Vec<Extent>,
    count: u32,
    bytes: u64,
}

impl Workload {
    fn new(extent: Extent, count: u32) -> Result<Self> {
        ensure!(
            (1..=4096).contains(&extent.width) && (1..=4096).contains(&extent.height),
            "texture dimensions must be in 1..=4096"
        );
        ensure!((1..=16).contains(&count), "--textures must be in 1..=16");
        let levels = u32::BITS - extent.width.max(extent.height).leading_zeros();
        let dimensions: Vec<_> = (0..levels)
            .map(|level| Extent {
                width: (extent.width >> level).max(1),
                height: (extent.height >> level).max(1),
            })
            .collect();
        let bytes = u64::from(count)
            * dimensions
                .iter()
                .map(|&size| bytes_per_mip(size) as u64)
                .sum::<u64>();
        ensure!(bytes <= 64 * 1024 * 1024, "upload set exceeds 64 MiB");
        Ok(Self {
            dimensions,
            count,
            bytes,
        })
    }
}

fn bytes_per_mip(size: Extent) -> usize {
    (size.width * size.height * FORMAT.block_size()) as usize
}

struct Payload {
    textures: Vec<Vec<Vec<u8>>>,
    blake3: String,
}

impl Payload {
    fn new(workload: &Workload, mut state: u32) -> Self {
        let mut hash = blake3::Hasher::new();
        let mut textures = Vec::with_capacity(workload.count as usize);
        for _ in 0..workload.count {
            let mut mips = Vec::with_capacity(workload.dimensions.len());
            for &size in &workload.dimensions {
                let mut bytes = vec![0; bytes_per_mip(size)];
                for pixel in bytes.as_chunks_mut::<4>().0 {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    *pixel = (state | 0xff00_0000).to_le_bytes();
                }
                hash.update(&bytes);
                mips.push(bytes);
            }
            textures.push(mips);
        }
        Self {
            textures,
            blake3: hash.finalize().to_hex().to_string(),
        }
    }

    fn uploads(&self, extent: Extent) -> Vec<TextureUpload<'_>> {
        self.textures
            .iter()
            .map(|mips| TextureUpload {
                extent,
                format: FORMAT,
                mips,
            })
            .collect()
    }
}

#[derive(Serialize)]
struct Receipt<'a> {
    version: u32,
    scope: &'static str,
    quantile_method: &'static str,
    format: &'static str,
    strategy: Strategy,
    backend: Backend,
    adapter: &'a str,
    driver: Option<&'a str>,
    validation: bool,
    debug_assertions: bool,
    executable_blake3: String,
    machine: machine::Machine,
    payload_blake3: [&'a str; 2],
    width: u32,
    height: u32,
    mip_levels: usize,
    textures_per_sample: u32,
    bytes_per_sample: u64,
    verified_mip_samples: usize,
    warmup: u32,
    samples_ns: Vec<u64>,
    completed_upload_ns: Distribution,
}

pub(crate) fn run(config: Config) -> Result<()> {
    let parent = receipt_directory(&config.output)?;
    let executable = std::env::current_exe().context("find benchmark executable")?;
    let executable_blake3 = inputs::hash_file(&executable)?;
    let machine = machine::collect();
    let workload = &config.workload;
    let extent = workload.dimensions[0];
    let payloads = [0x11ac_99fe, 0xdd01_7ebd].map(|seed| Payload::new(workload, seed));
    let uploads = payloads.each_ref().map(|payload| payload.uploads(extent));
    let mut target = Target::new(config.backend, probe::extent(workload), config.validation)?;
    let iterations = config.warmup + config.samples;
    let last = (iterations - 1) as usize % 2;
    let initial = target.upload(&uploads[1 - last], config.strategy)?;
    let verified = probe::verify(&mut target, workload, &uploads[1 - last], &initial)?;
    target.unload(initial)?;

    let mut samples_ns = Vec::with_capacity(config.samples as usize);
    for iteration in 0..iterations {
        let images = &uploads[iteration as usize % 2];
        let start = Instant::now();
        let handles = target.upload(images, config.strategy)?;
        let nanos = start.elapsed().as_nanos().try_into()?;
        if iteration >= config.warmup {
            samples_ns.push(nanos);
        }
        if iteration == iterations - 1 {
            probe::verify(&mut target, workload, images, &handles)?;
        }
        target.unload(handles)?;
    }
    let (adapter, driver) = target.adapter();
    let receipt = Receipt {
        version: 1,
        scope: SCOPE,
        quantile_method: "nearest_rank",
        format: "rgba8_srgb",
        strategy: config.strategy,
        backend: config.backend,
        adapter,
        driver,
        validation: config.validation,
        debug_assertions: cfg!(debug_assertions),
        executable_blake3,
        machine,
        payload_blake3: payloads.each_ref().map(|payload| payload.blake3.as_str()),
        width: extent.width,
        height: extent.height,
        mip_levels: workload.dimensions.len(),
        textures_per_sample: workload.count,
        bytes_per_sample: workload.bytes,
        verified_mip_samples: verified * 2,
        warmup: config.warmup,
        completed_upload_ns: Distribution::from_samples(samples_ns.iter().map(|&ns| ns as f64)),
        samples_ns,
    };
    write_receipt(&receipt, &config.output, parent)?;
    println!(
        "{} on {} | {} bytes in {} textures | {} measured uploads after {} warmup uploads",
        config.backend.as_str(),
        receipt.adapter,
        workload.bytes,
        workload.count,
        config.samples,
        config.warmup
    );
    println!("Verified {} GPU mip probes", receipt.verified_mip_samples);
    receipt.completed_upload_ns.print(SCOPE);
    println!("Receipt {}", config.output.display());
    Ok(())
}

enum Target {
    Wgpu(Box<zeph_rhi_wgpu::WgpuOffscreen>),
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Vulkan(Box<zeph_rhi_vulkan::VulkanOffscreen>),
}

impl Target {
    fn new(backend: Backend, extent: Extent, validation: bool) -> Result<Self> {
        match backend {
            Backend::Wgpu => Ok(Self::Wgpu(Box::new(zeph_rhi_wgpu::WgpuOffscreen::new(
                extent, validation,
            )?))),
            Backend::Vulkan => {
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                {
                    use zeph_rhi::{AntiAliasing, Options};
                    Ok(Self::Vulkan(Box::new(
                        zeph_rhi_vulkan::VulkanOffscreen::new_with_options(
                            extent,
                            Options {
                                anti_aliasing: AntiAliasing::Off,
                                gpu_timing: false,
                                validation,
                            },
                        )?,
                    )))
                }
                #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                bail!("native Vulkan texture uploads are unavailable on this platform")
            }
        }
    }

    fn upload(
        &mut self,
        images: &[TextureUpload<'_>],
        strategy: Strategy,
    ) -> Result<Vec<TextureHandle>> {
        let mut complete = |images: &[TextureUpload<'_>]| match self {
            Self::Wgpu(target) => {
                let handles = target.upload_textures(images)?;
                target.wait_for_uploads()?;
                Ok(handles)
            }
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Self::Vulkan(target) => target.upload_textures(images),
        };
        match strategy {
            Strategy::Batch => complete(images),
            Strategy::Single => {
                let mut handles = Vec::with_capacity(images.len());
                for image in images {
                    handles.extend(complete(std::slice::from_ref(image))?);
                }
                Ok(handles)
            }
        }
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<Vec<u8>> {
        match self {
            Self::Wgpu(target) => target.draw_rgba8(frame),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Self::Vulkan(target) => target.draw_rgba8(frame),
        }
    }

    fn unload(&mut self, handles: Vec<TextureHandle>) -> Result<()> {
        for handle in handles {
            match self {
                Self::Wgpu(target) => target.unload_texture(handle)?,
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                Self::Vulkan(target) => target.unload_texture(handle)?,
            }
        }
        Ok(())
    }

    fn adapter(&self) -> (&str, Option<&str>) {
        match self {
            Self::Wgpu(target) => (target.adapter_name(), target.driver_info()),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Self::Vulkan(target) => (target.adapter_name(), target.driver_info()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_arguments_bound_allocations_before_starting_a_device() -> Result<()> {
        let parse = |extra: &[&str]| {
            Config::parse(
                ["--backend", "wgpu", "--output", "textures.json"]
                    .into_iter()
                    .chain(extra.iter().copied())
                    .map(OsString::from),
            )
        };
        for flags in [
            &["--width", "0"][..],
            &["--textures", "17"],
            &["--height", "4097"],
            &["--samples", "0"],
            &["--strategy", "parallel"],
            &["--width", "4096", "--height", "4096"],
        ] {
            assert!(parse(flags).is_err(), "{flags:?}");
        }
        let config = parse(&["--textures", "2", "--width", "5", "--height", "3"])?.unwrap();
        assert_eq!(config.workload.dimensions.len(), 3);
        assert_eq!(config.workload.bytes, 2 * (60 + 8 + 4));
        Ok(())
    }
}
