use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, ensure};
use zeph_pack::export;

const USAGE: &str = "Usage: zeph-pack [--replace] <player-executable> <project-directory-or-manifest> <output-directory>";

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
    zeph_showcase_game::register()?;
    let mut args = std::env::args_os().skip(1);
    let mut first = args.next();
    if first.as_deref().is_some_and(|arg| arg == "--help") {
        ensure!(args.next().is_none(), "{USAGE}");
        println!("{USAGE}");
        return Ok(());
    }
    let replace = first.as_deref().is_some_and(|arg| arg == "--replace");
    if replace {
        first = args.next();
    }
    let player = PathBuf::from(first.context(USAGE)?);
    let project = PathBuf::from(args.next().context(USAGE)?);
    let output = PathBuf::from(args.next().context(USAGE)?);
    ensure!(args.next().is_none(), "{USAGE}");

    if replace {
        let receipt = export::replace(&player, &project, &output)?;
        if let Some(previous) = receipt.previous_output {
            println!("Previous package kept at {}", previous.display());
        }
    } else {
        export::pack(&player, &project, &output)?;
    }
    println!("Exported player package to {}", output.display());
    Ok(())
}
