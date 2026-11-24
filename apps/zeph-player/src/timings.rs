use std::{io::Write, path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_rhi::{AntiAliasing, Extent};

#[derive(Serialize)]
struct Sample {
    cpu_ns: u64,
    gpu_ns: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Presented,
    PresentedAscii,
    Headless,
}

#[derive(Default)]
pub(super) struct Timings {
    view: Option<(Extent, AntiAliasing)>,
    samples: Vec<Sample>,
}

impl Timings {
    pub fn record(
        &mut self,
        extent: Extent,
        anti_aliasing: AntiAliasing,
        cpu: Duration,
        gpu: Option<f64>,
    ) -> Result<()> {
        let view = (extent, anti_aliasing);
        ensure!(
            self.view.get_or_insert(view) == &view,
            "benchmark extent or anti-aliasing changed during sampling"
        );
        let gpu_ns = gpu.context("missing GPU timestamp for a presented benchmark frame")?;
        ensure!(
            gpu_ns.is_finite() && gpu_ns >= 0.0,
            "invalid GPU timestamp in benchmark frame"
        );
        self.samples.push(Sample {
            cpu_ns: cpu.as_nanos().try_into()?,
            gpu_ns,
        });
        Ok(())
    }

    pub fn write(
        &self,
        path: &Path,
        adapter: &str,
        driver: Option<&str>,
        mode: Mode,
    ) -> Result<()> {
        let (extent, anti_aliasing) = self.view.context("benchmark rendered no frames")?;
        #[derive(Serialize)]
        struct Build {
            profile: &'static str,
            rustc: &'static str,
            tracy: bool,
        }
        #[derive(Serialize)]
        struct Receipt<'a> {
            version: u32,
            adapter: &'a str,
            gpu_driver: Option<&'a str>,
            build: Build,
            mode: Mode,
            anti_aliasing: &'static str,
            gpu_scope: &'static str,
            width: u32,
            height: u32,
            samples: &'a [Sample],
        }
        let gpu_scope = if matches!(mode, Mode::PresentedAscii) {
            "GPU interval across ASCII frame commands"
        } else if anti_aliasing == AntiAliasing::Taa {
            "GPU interval across temporal frame commands"
        } else {
            "Sum of recorded GPU frame pass intervals"
        };
        let receipt = Receipt {
            version: 1,
            adapter,
            gpu_driver: driver,
            build: Build {
                profile: env!("ZEPH_PROFILE"),
                rustc: env!("ZEPH_RUSTC"),
                tracy: cfg!(feature = "tracy"),
            },
            mode,
            anti_aliasing: anti_aliasing.as_str(),
            gpu_scope,
            width: extent.width,
            height: extent.height,
            samples: &self.samples,
        };
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut file, &receipt)?;
        writeln!(file)?;
        file.persist_noclobber(path)
            .with_context(|| format!("save {}", path.display()))?;
        Ok(())
    }
}
