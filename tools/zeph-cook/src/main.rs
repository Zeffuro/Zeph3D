mod animation;
mod gltf_mesh;
mod preflight;
mod texture;

use std::{io::Write, path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("zeph-cook: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    const HELP: &str = "Usage:\n  zeph-cook mesh <source.gltf|source.glb> <asset-id> <output.zasset>\n  zeph-cook texture <source.png|source.ktx2> <asset-id> <output.zasset> [--ktx <executable>] [--linear]\n  zeph-cook anim <source.json> <asset-id> <output.zasset>";
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.is_none() || command.as_deref().is_some_and(|arg| arg == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let source = PathBuf::from(args.next().context(HELP)?);
    let name = args
        .next()
        .context(HELP)?
        .into_string()
        .ok()
        .context("asset ID must be UTF-8")?;
    let id = AssetId::parse(name)?;
    let output = PathBuf::from(args.next().context(HELP)?);
    ensure!(
        output.extension().is_some_and(|ext| ext == "zasset"),
        "output must end in .zasset"
    );

    let bytes = match command.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("mesh") => {
            ensure!(args.next().is_none(), "{HELP}");
            gltf_mesh::cook(&source, &id)?
        }
        Some("anim") => {
            ensure!(args.next().is_none(), "{HELP}");
            animation::cook(&source, &id)?
        }
        Some("texture") => {
            let mut ktx = None;
            let mut linear = false;
            while let Some(flag) = args.next() {
                match flag.to_str() {
                    Some("--ktx") if ktx.is_none() => ktx = Some(args.next().context(HELP)?),
                    Some("--linear") if !linear => linear = true,
                    _ => anyhow::bail!("{HELP}"),
                }
            }
            texture::cook(&source, &id, ktx.as_deref(), linear)?
        }
        _ => anyhow::bail!("{HELP}"),
    };
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(&output)
        .with_context(|| format!("install {}", output.display()))?;
    println!(
        "Cooked {id} into {} ({} bytes)",
        output.display(),
        bytes.len()
    );
    Ok(())
}
