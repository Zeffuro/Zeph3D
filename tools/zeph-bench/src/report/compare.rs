use std::{fs::File, io::BufReader, path::Path};

use anyhow::{Context, Result, ensure};

use super::{
    Distribution, Mode, QUANTILE_METHOD, Receipt, VERSION, cpu_scope, valid_gpu_scope,
    validate_graphics_metadata, validate_player_metadata, validate_window_mode,
};

pub(crate) fn compare(baseline: &Path, candidate: &Path) -> Result<bool> {
    let baseline = read(baseline).context("baseline receipt")?;
    let candidate = read(candidate).context("candidate receipt")?;
    ensure!(
        baseline.machine.power_mode == candidate.machine.power_mode,
        "benchmark power modes differ"
    );
    ensure!(
        baseline.machine == candidate.machine,
        "benchmark machine metadata differs"
    );
    ensure!(
        baseline.workload.gpu_driver == candidate.workload.gpu_driver,
        "benchmark GPU drivers differ"
    );
    ensure!(
        baseline.workload.build == candidate.workload.build,
        "benchmark player build metadata differs"
    );
    ensure!(
        baseline.workload.anti_aliasing == candidate.workload.anti_aliasing,
        "benchmark anti-aliasing settings differ"
    );
    ensure!(
        baseline.workload.window_mode == candidate.workload.window_mode,
        "benchmark window modes differ"
    );
    ensure!(
        baseline.workload == candidate.workload,
        "benchmark workloads differ"
    );
    ensure!(
        baseline.inputs.project_blake3 == candidate.inputs.project_blake3,
        "benchmark project fingerprints differ"
    );
    ensure!(
        baseline.inputs.assets == candidate.inputs.assets,
        "benchmark asset fingerprints differ"
    );
    ensure!(
        baseline.inputs.scene_documents == candidate.inputs.scene_documents,
        "benchmark scene document fingerprints differ"
    );
    ensure!(
        baseline.inputs.camera_path_blake3 == candidate.inputs.camera_path_blake3,
        "benchmark camera route fingerprints differ"
    );
    ensure!(
        baseline.timings.cpu_scope == candidate.timings.cpu_scope
            && baseline.timings.gpu_scope == candidate.timings.gpu_scope
            && baseline.timings.scopes == candidate.timings.scopes,
        "benchmark timing scopes differ"
    );

    let workload = &baseline.workload;
    println!(
        "{} on {} ({}) | {}x{} | {}",
        workload.scene,
        workload.backend.as_str(),
        workload.adapter,
        workload.width,
        workload.height,
        workload.mode.as_str()
    );
    let mut gate = Gate::Pass;
    for (name, baseline, candidate) in [
        ("CPU", &baseline.timings.cpu_ns, &candidate.timings.cpu_ns),
        ("GPU", &baseline.timings.gpu_ns, &candidate.timings.gpu_ns),
    ] {
        for ((percentile, before), (_, after)) in baseline
            .percentiles()
            .into_iter()
            .zip(candidate.percentiles())
        {
            gate = gate.max(compare_metric(name, percentile, before, after));
        }
    }
    println!("Regression gate {}", gate.label());
    Ok(gate != Gate::Fail)
}

fn read(path: &Path) -> Result<Receipt> {
    let load = || -> Result<_> {
        let reader = BufReader::new(File::open(path)?);
        let mut receipt: Receipt = serde_json::from_reader(reader)?;
        receipt.validate()?;
        Ok(receipt)
    };
    load().with_context(|| format!("read {}", path.display()))
}

impl Receipt {
    fn validate(&mut self) -> Result<()> {
        ensure!(
            self.version == VERSION,
            "unsupported receipt version {}",
            self.version
        );
        let workload = &self.workload;
        ensure!(
            workload.width > 0
                && workload.height > 0
                && !workload.scene.trim().is_empty()
                && !workload.adapter.trim().is_empty(),
            "invalid benchmark scene, adapter, or dimensions"
        );
        validate_player_metadata(workload.gpu_driver.as_deref(), workload.build.as_ref())?;
        validate_window_mode(workload.mode, workload.window_mode)?;
        validate_graphics_metadata(
            workload.graphics_api.as_deref(),
            workload.graphics_features.as_ref(),
        )?;
        let total = workload
            .warmup_frames
            .checked_add(workload.sample_frames)
            .context("benchmark frame count overflow")?;
        let counts = (workload.presented_frames, workload.headless_frames);
        let expected = match workload.mode {
            Mode::Presented => (Some(total), None),
            Mode::Headless => (None, Some(total)),
        };
        ensure!(counts == expected, "invalid benchmark mode or frame count");
        self.machine.validate()?;
        self.inputs.validate()?;
        let timings = &mut self.timings;
        ensure!(
            timings.quantile_method == QUANTILE_METHOD,
            "unsupported benchmark quantile method"
        );
        ensure!(
            timings.cpu_scope == cpu_scope(workload.mode)
                && valid_gpu_scope(workload.mode, workload.anti_aliasing, &timings.gpu_scope),
            "unsupported benchmark timing scope"
        );
        ensure!(
            workload.sample_frames != 0 && timings.samples.len() == workload.sample_frames as usize,
            "benchmark sample count does not match the workload"
        );
        ensure!(
            timings
                .samples
                .iter()
                .all(|sample| sample.gpu_ns.is_finite() && sample.gpu_ns >= 0.0),
            "invalid benchmark GPU sample"
        );
        ensure!(
            workload.warmup_frames != 0 || timings.warmup_cpu_wall_sum_ns == 0,
            "benchmark reports warmup time without warmup frames"
        );
        timings
            .scopes
            .validate(&timings.samples, workload.warmup_frames as usize)?;
        timings
            .stage_summary
            .validate(&timings.scopes.summarize(&timings.samples))?;
        let cpu =
            Distribution::from_samples(timings.samples.iter().map(|sample| sample.cpu_ns as f64));
        let gpu = Distribution::from_samples(timings.samples.iter().map(|sample| sample.gpu_ns));
        timings
            .cpu_ns
            .check_percentiles(&cpu)
            .context("CPU distribution")?;
        timings
            .gpu_ns
            .check_percentiles(&gpu)
            .context("GPU distribution")?;
        timings.cpu_ns = cpu;
        timings.gpu_ns = gpu;
        Ok(())
    }
}

impl Distribution {
    fn percentiles(&self) -> [(&'static str, f64); 3] {
        [("p50", self.p50), ("p95", self.p95), ("p99", self.p99)]
    }

    pub(super) fn check_percentiles(&self, actual: &Self) -> Result<()> {
        ensure!(
            self.mean.is_finite()
                && self.mean >= 0.0
                && self.population_stddev.is_finite()
                && self.population_stddev >= 0.0,
            "invalid benchmark summary"
        );
        for ((name, claimed), (_, expected)) in self
            .percentiles()
            .into_iter()
            .chain([("min", self.min), ("max", self.max)])
            .zip(
                actual
                    .percentiles()
                    .into_iter()
                    .chain([("min", actual.min), ("max", actual.max)]),
            )
        {
            ensure!(
                claimed == expected || (claimed / expected - 1.0).abs() <= 8.0 * f64::EPSILON,
                "benchmark {name} does not match the recorded samples"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Gate {
    Pass,
    Investigate,
    Fail,
}

impl Gate {
    fn label(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Investigate => "investigate",
            Self::Fail => "fail",
        }
    }
}

fn compare_metric(name: &str, percentile: &str, baseline: f64, candidate: f64) -> Gate {
    let (change, gate) = if baseline == 0.0 && candidate > 0.0 {
        (
            "increase from zero, percentage undefined".to_owned(),
            Gate::Fail,
        )
    } else {
        let percent = if baseline == 0.0 {
            0.0
        } else {
            (candidate - baseline) / baseline * 100.0
        };
        let adjusted = percent + 8.0 * f64::EPSILON * 100.0;
        let gate = if adjusted >= 8.0 {
            Gate::Fail
        } else if adjusted >= 5.0 {
            Gate::Investigate
        } else {
            Gate::Pass
        };
        (format!("{percent:+.4}%"), gate)
    };
    println!(
        "{name} {percentile} | {baseline:.3} ns -> {candidate:.3} ns | {change} | {}",
        gate.label()
    );
    gate
}
