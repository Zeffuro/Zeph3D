use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, ensure};
use zeph_pack::export;
use zeph_streamline::ExportPolicy;

mod dlss;

const USAGE: &str = "Usage: zeph-pack [--replace] [--nvidia omit|if-available|require] [--nvidia-cache <folder>] <player-executable> <project-directory-or-manifest> <output-directory>\n       zeph-pack check-native <package-directory> <assembly-receipt-blake3>\n       zeph-pack dlss info|install";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("zeph-pack: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut first = args.next();
    if first.as_deref().is_some_and(|arg| arg == "dlss") {
        return dlss::run(args);
    }
    if first.as_deref().is_some_and(|arg| arg == "check-native") {
        let package = PathBuf::from(args.next().context(USAGE)?);
        let hash = args.next().context(USAGE)?;
        ensure!(args.next().is_none(), "{USAGE}");
        let receipt = export::check_native(&package, hash.to_str().context(USAGE)?)?;
        println!("{}", serde_json::to_string_pretty(&receipt)?);
        return Ok(());
    }
    if first.as_deref().is_some_and(|arg| arg == "--help") {
        ensure!(args.next().is_none(), "{USAGE}");
        println!("{USAGE}");
        return Ok(());
    }
    zeph_showcase_game::register()?;
    let mut replace = false;
    let mut policy = None;
    let mut cache = None;
    loop {
        match first.as_deref().and_then(std::ffi::OsStr::to_str) {
            Some("--replace") if !replace => replace = true,
            Some("--nvidia") if policy.is_none() => {
                let value = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
                    Some("omit") => ExportPolicy::Omit,
                    Some("if-available") => ExportPolicy::IfAvailable,
                    Some("require") => ExportPolicy::Require,
                    _ => anyhow::bail!("{USAGE}"),
                };
                policy = Some(value);
            }
            Some("--nvidia-cache") if cache.is_none() => {
                cache = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            _ => break,
        }
        first = args.next();
    }
    let player = PathBuf::from(first.context(USAGE)?);
    let project = PathBuf::from(args.next().context(USAGE)?);
    let output = PathBuf::from(args.next().context(USAGE)?);
    ensure!(args.next().is_none(), "{USAGE}");

    let receipt = export::pack_with_nvidia(
        &player,
        &project,
        &output,
        replace,
        export::NvidiaExport {
            policy: policy.unwrap_or_default(),
            cache: cache.as_deref(),
        },
    )?;
    if let Some(previous) = receipt.previous_output {
        println!("Previous package kept at {}", previous.display());
    }
    if policy.is_some_and(|value| value != ExportPolicy::Omit) {
        println!("{}", receipt.nvidia.summary());
    }
    println!("Exported player package to {}", output.display());
    Ok(())
}
