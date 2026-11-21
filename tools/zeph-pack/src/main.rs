mod export;

use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, ensure};

const USAGE: &str = "Usage: zeph-pack <player-executable> <project-directory> <output-directory>";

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
    let first = args.next();
    if first.as_deref().is_some_and(|arg| arg == "--help") {
        ensure!(args.next().is_none(), "{USAGE}");
        println!("{USAGE}");
        return Ok(());
    }
    let player = PathBuf::from(first.context(USAGE)?);
    let project = PathBuf::from(args.next().context(USAGE)?);
    let output = PathBuf::from(args.next().context(USAGE)?);
    ensure!(args.next().is_none(), "{USAGE}");

    export::pack(&player, &project, &output)?;
    println!("Exported player package to {}", output.display());
    Ok(())
}
