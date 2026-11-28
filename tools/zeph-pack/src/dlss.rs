use std::{ffi::OsString, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use zeph_streamline::{
    ARCHIVE_BYTES, ARCHIVE_SHA256, ARCHIVE_URL, BRIDGE_ABI, BRIDGE_NAME, Configuration,
    FRAMEWORK_TERMS, REFLEX_TERMS, RTX_TERMS, Source, cache_root, destination, install,
};

const USAGE: &str = "zeph-pack dlss info\nzeph-pack dlss install --studio-authorized (--download | --archive <zip>) [--project <manifest> | --frame-generation] [--bridge <dll>] [--cache <folder>]\nzeph-pack dlss build-bridge <official-zip> <bridge-source-directory> <engine-tools-directory>";

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let Some(command) = args.next() else {
        println!("{USAGE}");
        return Ok(());
    };
    if command == "info" {
        ensure!(args.next().is_none(), "{USAGE}");
        println!("NVIDIA Streamline 2.14.16 for Windows x64");
        println!("Official source: {ARCHIVE_URL}");
        println!("Download: {ARCHIVE_BYTES} bytes, SHA-256 {ARCHIVE_SHA256}");
        println!(
            "Framework license: {FRAMEWORK_TERMS}\nRTX SDK terms: {RTX_TERMS}\nReflex terms: {REFLEX_TERMS}"
        );
        if let Ok(cache) = cache_root() {
            println!("Default cache: {}", destination(&cache).display());
        }
        println!(
            "Requires Zeph bridge ABI {BRIDGE_ABI}. Review the terms before acquiring the developer SDK. Public engine downloads omit NVIDIA files."
        );
        return Ok(());
    }
    if command == "build-bridge" {
        let zip = PathBuf::from(args.next().context(USAGE)?);
        let source = PathBuf::from(args.next().context(USAGE)?);
        let output = PathBuf::from(args.next().context(USAGE)?);
        ensure!(args.next().is_none(), "{USAGE}");
        zeph_streamline::build_bridge(&zip, &source, &output)?;
        println!(
            "Installed bridge ABI {BRIDGE_ABI} at {}",
            output.join(BRIDGE_NAME).display()
        );
        return Ok(());
    }
    ensure!(command == "install", "{USAGE}");
    let mut download = false;
    let mut archive = None;
    let mut bridge = None;
    let mut cache = None;
    let mut authorized = false;
    let mut project = None;
    let mut config = Configuration::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--download") if !download => download = true,
            Some("--archive") if archive.is_none() => {
                archive = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--bridge") if bridge.is_none() => {
                bridge = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--cache") if cache.is_none() => {
                cache = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--project") if project.is_none() => {
                project = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--studio-authorized") if !authorized => authorized = true,
            Some("--frame-generation") if !config.frame_generation => {
                config.frame_generation = true
            }
            _ => bail!("{USAGE}"),
        }
    }
    let source = match (download, &archive) {
        (true, None) => Source::Download,
        (false, Some(path)) => Source::Archive(path),
        _ => bail!("{USAGE}"),
    };
    if let Some(project) = project {
        ensure!(
            !config.frame_generation,
            "--project and --frame-generation cannot be combined"
        );
        zeph_showcase_game::register()?;
        config = if project.is_dir() {
            zeph_render::Project::load(&project)
        } else {
            zeph_render::Project::load_manifest(&project)
        }?
        .nvidia()
        .context("Enable NVIDIA DLSS for this title first")?;
    }
    let bridge = bridge.map_or_else(
        || Ok::<_, std::io::Error>(std::env::current_exe()?.with_file_name(BRIDGE_NAME)),
        Ok,
    )?;
    let cache = cache.map_or_else(cache_root, Ok)?;
    let result = install(&cache, config, source, &bridge, authorized, |progress| {
        if !matches!(progress, zeph_streamline::Progress::Download(_)) {
            eprintln!("{progress:?}");
        }
        Ok(())
    })?;
    let action = if result.reused { "Reused" } else { "Installed" };
    println!(
        "{action} verified Streamline at {}",
        result.directory.display()
    );
    Ok(())
}
