use std::{
    fs::{self, File},
    path::{Component, Path},
    process::Command,
};

use anyhow::{Context, Result, ensure};

use crate::{BRIDGE_NAME, archive, bridge_abi};

pub fn build_bridge(zip: &Path, source: &Path, destination: &Path) -> Result<()> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "The Zeph bridge requires Windows x64"
    );
    let source =
        std::path::absolute(source).context("Locate the Zeph Streamline bridge sources")?;
    ensure!(
        source.join("CMakeLists.txt").is_file(),
        "Locate the Zeph Streamline bridge sources"
    );
    let destination = destination
        .canonicalize()
        .context("Create the engine tools directory first")?;
    let scratch = tempfile::Builder::new().prefix("zeph-bridge-").tempdir()?;
    let sdk = scratch.path().join("sdk");
    let build = scratch.path().join("build");
    let release = scratch.path().join("release");
    let mut archive = archive::open(zip)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if !entry.is_file() || !entry.name()?.starts_with("include/") {
            continue;
        }
        let path = entry.enclosed_name().context("Invalid SDK header path")?;
        ensure!(
            path.components()
                .all(|part| matches!(part, Component::Normal(_))),
            "Invalid SDK header path"
        );
        let target = sdk.join(path);
        fs::create_dir_all(target.parent().context("SDK header has no parent")?)?;
        std::io::copy(&mut entry, &mut File::create_new(target)?)?;
    }
    drop(archive);
    ensure!(
        sdk.join("include/sl_dlss.h").is_file(),
        "DLSS headers are missing from the pinned SDK"
    );
    let mut sdk_option = std::ffi::OsString::from("-DSTREAMLINE_SDK=");
    sdk_option.push(&sdk);
    cmake(
        Command::new("cmake")
            .arg("-S")
            .arg(source)
            .arg("-B")
            .arg(&build)
            .args(["-A", "x64"])
            .arg(sdk_option),
        "configure the Zeph bridge",
    )?;
    cmake(
        Command::new("cmake")
            .arg("--build")
            .arg(&build)
            .args(["--config", "Release"]),
        "build the Zeph bridge",
    )?;
    cmake(
        Command::new("cmake")
            .arg("--install")
            .arg(&build)
            .args(["--config", "Release", "--prefix"])
            .arg(&release),
        "stage the Zeph bridge",
    )?;
    let bridge = release.join(BRIDGE_NAME);
    bridge_abi(&bridge)?;
    let mut output = tempfile::NamedTempFile::new_in(&destination)?;
    std::io::copy(&mut File::open(bridge)?, output.as_file_mut())?;
    output.as_file().sync_all()?;
    output.persist(destination.join(BRIDGE_NAME)).context(
        "Install the ABI-checked Zeph bridge. Close running tools and retry if the DLL is in use",
    )?;
    Ok(())
}

fn cmake(command: &mut Command, operation: &str) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Run CMake to {operation}"))?;
    ensure!(status.success(), "CMake could not {operation} ({status})");
    Ok(())
}
