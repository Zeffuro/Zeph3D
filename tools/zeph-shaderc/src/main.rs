mod compile;
mod generate;
mod reflection;
mod spec;

use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, ensure};

const USAGE: &str = "Usage: zeph-shaderc [--slangc <executable>] <shader.json> <output-directory>";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("zeph-shaderc: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut first = args.next();
    if first.as_deref().is_some_and(|arg| arg == "--help") {
        ensure!(args.next().is_none(), "{USAGE}");
        println!("{USAGE}");
        return Ok(());
    }
    let compiler = if first.as_deref().is_some_and(|arg| arg == "--slangc") {
        let compiler = args.next().context(USAGE)?;
        first = args.next();
        Some(compiler)
    } else {
        None
    };
    let manifest = PathBuf::from(first.context(USAGE)?);
    let output = PathBuf::from(args.next().context(USAGE)?);
    ensure!(args.next().is_none(), "{USAGE}");
    let compiler = compiler
        .or_else(|| std::env::var_os("SLANGC"))
        .context("set SLANGC or pass --slangc <executable>")?;
    compile::shader(&PathBuf::from(compiler), &manifest, &output)?;
    println!("Compiled shader into {}", output.display());
    Ok(())
}
