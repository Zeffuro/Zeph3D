use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    Configuration, archive,
    manifest::{
        ARCHIVE_SHA256, BRIDGE_ABI, BRIDGE_NAME, VERSION, bridge_abi, files, regular, sha256,
        verify_payload,
    },
};

const RECEIPT: &str = "studio-setup.json";

pub enum Source<'a> {
    Download,
    Archive(&'a Path),
}

#[derive(Clone, Copy, Debug)]
pub enum Progress {
    VerifyExisting,
    Download(u64),
    VerifyArchive,
    Extract(&'static str),
    Commit,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    version: String,
    archive_sha256: String,
    bridge_sha256: String,
    bridge_abi: u32,
    generation: bool,
    accepted_at_unix_seconds: u64,
}

pub struct VerifiedInstall {
    pub directory: PathBuf,
    pub payload: Vec<PathBuf>,
    pub bridge_sha256: String,
    pub reused: bool,
}

impl VerifiedInstall {
    pub fn verify_staged(&self, directory: &Path, config: Configuration) -> Result<()> {
        verify_payload(directory, true, config.frame_generation)?;
        ensure!(
            sha256(&mut regular(&directory.join(BRIDGE_NAME))?)? == self.bridge_sha256,
            "The Zeph bridge changed during packaging. Retry with a verified installation"
        );
        Ok(())
    }
}

pub fn destination(root: &Path) -> PathBuf {
    root.join(VERSION).join(format!("win-x64-abi-{BRIDGE_ABI}"))
}

pub fn verify_cache(root: &Path, config: Configuration) -> Result<VerifiedInstall> {
    verify(&destination(root), config)
}

fn verify(directory: &Path, config: Configuration) -> Result<VerifiedInstall> {
    ensure!(
        directory.symlink_metadata()?.file_type().is_dir(),
        "Streamline runtime is not an owned directory"
    );
    let file = regular(&directory.join(RECEIPT))
        .context("Streamline setup receipt missing. Run DLSS setup")?;
    ensure!(
        file.metadata()?.len() <= 4096,
        "Invalid Streamline setup receipt"
    );
    let receipt: Receipt =
        serde_json::from_reader(file).context("Read the Streamline setup receipt")?;
    ensure!(
        receipt.version == VERSION
            && receipt.archive_sha256 == ARCHIVE_SHA256
            && receipt.bridge_abi == BRIDGE_ABI,
        "Streamline setup is from a different release or bridge ABI. Repeat setup with the current tools"
    );
    ensure!(
        !config.frame_generation || receipt.generation,
        "Frame Generation files were not selected during setup"
    );
    let payload = verify_payload(directory, true, config.frame_generation)?;
    let bridge_sha256 = sha256(&mut regular(&directory.join(BRIDGE_NAME))?)?;
    ensure!(
        bridge_sha256 == receipt.bridge_sha256,
        "Installed Zeph bridge changed. Repeat setup with the matching tools"
    );
    Ok(VerifiedInstall {
        directory: directory.to_owned(),
        payload,
        bridge_sha256,
        reused: true,
    })
}

pub fn install(
    root: &Path,
    config: Configuration,
    source: Source<'_>,
    bridge: &Path,
    studio_authorized: bool,
    mut progress: impl FnMut(Progress) -> Result<()>,
) -> Result<VerifiedInstall> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "DLSS setup requires Windows x64"
    );
    ensure!(
        studio_authorized,
        "Review the pinned NVIDIA terms and confirm studio-authorized acquisition"
    );
    bridge_abi(bridge)?;
    let bridge_sha256 = sha256(&mut regular(bridge)?)?;
    let destination = destination(root);
    let parent = destination
        .parent()
        .context("Missing Streamline cache parent")?;
    fs::create_dir_all(parent)?;
    let parent = parent.canonicalize()?;
    let destination = parent.join(destination.file_name().unwrap());
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join("setup.lock"))?;
    lock.try_lock()
        .context("Another Streamline setup is running. Wait for it to finish and retry")?;
    progress(Progress::VerifyExisting)?;
    if let Ok(existing) = verify(&destination, config)
        && existing.bridge_sha256 == bridge_sha256
    {
        if let Source::Archive(path) = source {
            progress(Progress::VerifyArchive)?;
            archive::open(path)?;
        }
        return Ok(existing);
    }

    let staging = tempfile::Builder::new()
        .prefix("zeph-setup-")
        .tempdir_in(&parent)?;
    let staged = staging.path().join("runtime");
    fs::create_dir(&staged)?;
    let download = staging.path().join("nvidia.zip");
    let input = match source {
        Source::Archive(path) => path,
        Source::Download => {
            archive::download(&download, &mut |bytes| progress(Progress::Download(bytes)))?;
            &download
        }
    };
    progress(Progress::VerifyArchive)?;
    let mut archive = archive::open(input)?;
    for spec in files(true, config.frame_generation) {
        progress(Progress::Extract(spec.name))?;
        archive::extract(&mut archive, spec, &staged)?;
    }
    drop(archive);
    fs::copy(bridge, staged.join(BRIDGE_NAME))?;
    let mut receipt = File::create_new(staged.join(RECEIPT))?;
    serde_json::to_writer_pretty(
        &mut receipt,
        &Receipt {
            version: VERSION.into(),
            archive_sha256: ARCHIVE_SHA256.into(),
            bridge_sha256,
            bridge_abi: BRIDGE_ABI,
            generation: config.frame_generation,
            accepted_at_unix_seconds: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        },
    )?;
    receipt.write_all(b"\n")?;
    receipt.sync_all()?;
    drop(receipt);

    let mut installed = verify(&staged, config)?;
    progress(Progress::Commit)?;
    match destination.symlink_metadata() {
        Ok(metadata) => {
            ensure!(
                metadata.file_type().is_dir(),
                "Streamline cache destination is not an owned directory"
            );
            zeph_fs::exchange_directories(&staged, &destination, &staging.path().join("swap"))
                .context("Replace the previous runtime atomically. Close any running Play sessions and retry")?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            zeph_fs::install_directory(&staged, &destination)
                .context("Install the verified Streamline runtime")?;
        }
        Err(error) => return Err(error.into()),
    }
    for path in &mut installed.payload {
        *path = destination.join(path.file_name().unwrap());
    }
    installed.directory = destination;
    installed.reused = false;
    Ok(installed)
}
