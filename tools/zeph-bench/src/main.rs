#![forbid(unsafe_code)]

mod args;
#[cfg(feature = "buffer-bench")]
mod buffers;
mod inputs;
mod machine;
#[cfg(feature = "render-bench")]
mod render;
mod report;
#[cfg(feature = "texture-bench")]
mod textures;

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, ensure};

use args::{Action, AntiAliasing, Config, HELP, Mode};
use report::{PlayerTiming, Receipt};

fn main() -> ExitCode {
    match run() {
        Ok(status) => status,
        Err(error) => {
            eprintln!("zeph-bench: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    match Action::parse(std::env::args_os().skip(1))? {
        Some(Action::Scene(config)) => {
            run_scene(&config)?;
            Ok(ExitCode::SUCCESS)
        }
        #[cfg(feature = "buffer-bench")]
        Some(Action::Buffers(config)) => {
            buffers::run(config)?;
            Ok(ExitCode::SUCCESS)
        }
        #[cfg(feature = "texture-bench")]
        Some(Action::Textures(config)) => {
            textures::run(config)?;
            Ok(ExitCode::SUCCESS)
        }
        #[cfg(feature = "render-bench")]
        Some(Action::Render(config)) => {
            render::run(config)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Action::Compare {
            baseline,
            candidate,
        }) => Ok(if report::compare(&baseline, &candidate)? {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        }),
        None => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_scene(config: &Config) -> Result<()> {
    let output_parent = receipt_directory(&config.output)?;
    let inputs_before = inputs::fingerprint(&config.player, &config.project)?;
    let machine = machine::collect();
    let temp = tempfile::tempdir().context("create player timing directory")?;
    let timing_path = temp.path().join("timing.json");

    let timing = run_player(config, &timing_path)?;
    let inputs_after = inputs::fingerprint(&config.player, &config.project)?;
    ensure!(
        inputs_after == inputs_before,
        "player, project, or assets changed while benchmarking"
    );
    let receipt = Receipt::new(config, timing, machine, inputs_before)?;
    write_receipt(&receipt, &config.output, output_parent)?;
    receipt.print_summary(&config.output);
    Ok(())
}

fn run_player(config: &Config, timing_path: &Path) -> Result<PlayerTiming> {
    let mut command = Command::new(&config.player);
    command
        .arg("--project")
        .arg(&config.project)
        .arg("--scene")
        .arg(&config.scene)
        .arg("--backend")
        .arg(config.backend.as_str())
        .arg("--frames")
        .arg(config.total_frames.to_string())
        .arg("--gpu-timing")
        .arg("--timings-json")
        .arg(timing_path);
    if config.mode == Mode::Headless {
        command.arg("--headless");
    }
    if config.anti_aliasing != AntiAliasing::Off {
        command.args(["--aa", config.anti_aliasing.as_str()]);
    }
    let status = command
        .status()
        .with_context(|| format!("run player {}", config.player.display()))?;
    ensure!(status.success(), "player failed with {status}");

    let file = File::open(timing_path).context("player did not write timing JSON")?;
    serde_json::from_reader(BufReader::new(file)).context("decode player timing JSON")
}

fn receipt_directory(output: &Path) -> Result<&Path> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("create receipt directory {}", parent.display()))?;
    ensure!(
        !output.try_exists()?,
        "receipt already exists at {}",
        output.display()
    );
    Ok(parent)
}

fn write_receipt(receipt: &impl serde::Serialize, output: &Path, parent: &Path) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(parent).context("create temporary receipt")?;
    let mut writer = BufWriter::new(temp.as_file_mut());
    serde_json::to_writer_pretty(&mut writer, receipt).context("encode benchmark receipt")?;
    writeln!(writer)?;
    writer.flush()?;
    drop(writer);
    temp.as_file().sync_all()?;
    temp.persist_noclobber(output)
        .map_err(|error| error.error)
        .with_context(|| format!("install {}", output.display()))?;
    Ok(())
}
