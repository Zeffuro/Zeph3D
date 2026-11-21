use std::{ffi::OsString, path::PathBuf, time::Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use zeph_rhi::{BufferCopy, BufferDesc, BufferDevice, BufferRole};

use crate::{
    args::Backend, inputs, machine, receipt_directory, report::Distribution, write_receipt,
};

const SCOPE: &str =
    "Map and write upload buffer, then submit and wait for its copy to device memory";

pub(crate) struct Config {
    backend: Backend,
    output: PathBuf,
    bytes: usize,
    warmup: u32,
    samples: u32,
    validation: bool,
}

impl Config {
    pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut backend = None;
        let mut output = None;
        let mut bytes = 1024 * 1024;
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
                Some("--bytes") => bytes = number(value()?, "--bytes")?,
                Some("--warmup") => warmup = number(value()?, "--warmup")?,
                Some("--samples") => samples = number(value()?, "--samples")?,
                Some("--validation") => validation = true,
                Some("--help" | "-h") => return Ok(None),
                _ => bail!("unknown argument {flag:?}. See buffers --help."),
            }
        }
        BufferDesc {
            size: bytes,
            role: BufferRole::Upload,
        }
        .validate()?;
        ensure!(
            samples > 0 && u64::from(warmup) + u64::from(samples) <= 100_000,
            "buffer benchmark requires at least one sample and at most 100,000 total iterations"
        );
        Ok(Some(Self {
            backend: backend.context("--backend is required")?,
            output: output.context("--output is required")?,
            bytes,
            warmup,
            samples,
            validation,
        }))
    }
}

fn number<T: std::str::FromStr>(value: OsString, flag: &str) -> Result<T> {
    value
        .to_str()
        .and_then(|value| value.parse().ok())
        .with_context(|| format!("{flag} expects a nonnegative integer"))
}

#[derive(Serialize)]
struct Receipt<'a> {
    version: u32,
    scope: &'static str,
    quantile_method: &'static str,
    backend: Backend,
    adapter: &'a str,
    driver: Option<&'a str>,
    validation: bool,
    debug_assertions: bool,
    executable_blake3: String,
    machine: machine::Machine,
    bytes_per_upload: usize,
    warmup: u32,
    samples: Vec<Sample>,
    upload_ns: Distribution,
    host_write_ns: Distribution,
    submit_wait_ns: Distribution,
}

#[derive(Serialize)]
struct Sample {
    host_write_ns: u64,
    submit_wait_ns: u64,
}

pub(crate) fn run(config: Config) -> Result<()> {
    let parent = receipt_directory(&config.output)?;
    let executable = std::env::current_exe().context("find benchmark executable")?;
    let executable_blake3 = inputs::hash_file(&executable)?;
    let machine = machine::collect();
    let mut device = new_device(config.backend, config.validation)?;
    let mut allocate = |role| {
        device.create_buffer(BufferDesc {
            size: config.bytes,
            role,
        })
    };
    let upload = allocate(BufferRole::Upload)?;
    let gpu = allocate(BufferRole::Device)?;
    let readback = allocate(BufferRole::Readback)?;
    let input = [
        pattern(config.bytes, 0x11ac_99fe),
        pattern(config.bytes, 0xdd01_7ebd),
    ];
    let upload_copy = BufferCopy {
        source: upload,
        destination: gpu,
    };
    let readback_copy = BufferCopy {
        source: gpu,
        destination: readback,
    };
    let last = (config.warmup + config.samples - 1) as usize % 2;
    device.write_upload(upload, &input[1 - last])?;
    device.submit_copies(&[upload_copy, readback_copy])?;
    ensure!(
        device.read_buffer(readback)? == input[1 - last],
        "initial buffer round trip changed the input"
    );

    let mut samples = Vec::with_capacity(config.samples as usize);
    for iteration in 0..(config.warmup + config.samples) {
        let bytes = &input[iteration as usize % 2];
        let start = Instant::now();
        device.write_upload(upload, bytes)?;
        let written = Instant::now();
        device.submit_copies(&[upload_copy])?;
        let completed = Instant::now();
        if iteration >= config.warmup {
            samples.push(Sample {
                host_write_ns: (written - start).as_nanos().try_into()?,
                submit_wait_ns: (completed - written).as_nanos().try_into()?,
            });
        }
    }
    device.submit_copies(&[readback_copy])?;
    ensure!(
        device.read_buffer(readback)? == input[last],
        "final buffer round trip changed the input"
    );
    for handle in [readback, gpu, upload] {
        device.destroy_buffer(handle)?;
    }
    let receipt = Receipt {
        version: 1,
        scope: SCOPE,
        quantile_method: "nearest_rank",
        backend: config.backend,
        adapter: device.adapter_name(),
        driver: device.driver_info(),
        validation: config.validation,
        debug_assertions: cfg!(debug_assertions),
        executable_blake3,
        machine,
        bytes_per_upload: config.bytes,
        warmup: config.warmup,
        upload_ns: Distribution::from_samples(
            samples
                .iter()
                .map(|sample| sample.host_write_ns as f64 + sample.submit_wait_ns as f64),
        ),
        host_write_ns: Distribution::from_samples(
            samples.iter().map(|sample| sample.host_write_ns as f64),
        ),
        submit_wait_ns: Distribution::from_samples(
            samples.iter().map(|sample| sample.submit_wait_ns as f64),
        ),
        samples,
    };
    write_receipt(&receipt, &config.output, parent)?;
    println!(
        "{} on {} | {} bytes | {} measured uploads after {} warmup uploads",
        config.backend.as_str(),
        receipt.adapter,
        config.bytes,
        config.samples,
        config.warmup,
    );
    receipt.upload_ns.print(SCOPE);
    receipt.host_write_ns.print("Host write");
    receipt
        .submit_wait_ns
        .print("Copy submission and completion");
    println!("Receipt {}", config.output.display());
    Ok(())
}

fn new_device(backend: Backend, validation: bool) -> Result<Box<dyn BufferDevice>> {
    match backend {
        Backend::Wgpu => Ok(Box::new(zeph_rhi_wgpu::WgpuBufferDevice::new(validation)?)),
        Backend::Vulkan => {
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            {
                Ok(Box::new(zeph_rhi_vulkan::VulkanBufferDevice::new(
                    validation,
                )?))
            }
            #[cfg(not(any(target_os = "windows", target_os = "linux")))]
            bail!(
                "native Vulkan buffer transfers are unavailable on this platform. Try --backend wgpu."
            )
        }
    }
}

fn pattern(size: usize, mut state: u32) -> Vec<u8> {
    let mut bytes = vec![0; size];
    let (words, _) = bytes.as_chunks_mut::<4>();
    for word in words {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *word = state.to_le_bytes();
    }
    bytes
}
