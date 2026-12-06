use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::{
    ASSETS, COPY_CHUNK, Phase, PlayerHeader, Progress, Stage, Target, Validation,
    inspect_player_header, output_path, receipt::SavedRecord, resume, verify,
};

const VERSION: u32 = 1;
const MAX_RETURNED_RECEIPT_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReceipt {
    pub version: u32,
    pub target: Target,
    pub architecture: String,
    pub assembly_blake3: String,
    pub validation: Validation,
    pub started_at: ReceiptTimestamp,
    pub validated_at: ReceiptTimestamp,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptTimestamp {
    pub secs_since_epoch: u64,
    pub nanos_since_epoch: u32,
}

impl ReceiptTimestamp {
    fn now() -> Result<Self> {
        let duration = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        Ok(Self {
            secs_since_epoch: duration.as_secs(),
            nanos_since_epoch: duration.subsec_nanos(),
        })
    }

    fn valid(self) -> bool {
        self.nanos_since_epoch < 1_000_000_000
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "status", content = "value")]
pub enum NativeReview {
    Accepted(NativeReceipt),
    Rejected(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct NativeRunnerInfo {
    pub assembly_blake3: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<NativeReview>,
}

pub fn check_native(package: &Path, expected_assembly_blake3: &str) -> Result<NativeReceipt> {
    let started_at = ReceiptTimestamp::now()?;
    let expected = blake3::Hash::from_hex(expected_assembly_blake3)
        .context("Enter the assembly receipt BLAKE3 from the exporting editor")?;
    let package = output_path(package, true)?;
    ensure!(
        package.is_dir() && package.canonicalize()? == package,
        "Native validation requires an ordinary package directory"
    );
    let bytes = resume::assembly_bytes(&package)?;
    ensure!(
        blake3::hash(&bytes) == expected,
        "Assembly receipt BLAKE3 does not match"
    );
    let saved: SavedRecord = serde_json::from_slice(&bytes).context("Read the assembly receipt")?;
    let evidence = &saved.evidence;
    ensure!(
        evidence.version == VERSION
            && evidence.source_player_hash_verified
            && evidence.player_blake3 == evidence.player_source_blake3
            && evidence.validation == Validation::RequiresNativeRunner,
        "Expected a cross-target assembly receipt with a verified player artifact"
    );
    ensure!(
        evidence.target != Target::CurrentHost && evidence.target.local(),
        "This package must be checked on its {} target",
        evidence.target.directory()
    );
    let player_name = evidence.target.player_name();
    let player_record = evidence
        .content
        .iter()
        .find(|entry| entry.path == player_name)
        .context("The assembly receipt has no player")?;
    ensure!(
        player_record.blake3 == evidence.player_blake3,
        "The assembly receipt disagrees about its player"
    );
    let mut scratch = tempfile::Builder::new();
    scratch.prefix(".zeph-native-check-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        scratch.permissions(fs::Permissions::from_mode(0o700));
    }
    let scratch = scratch
        .tempdir()
        .context("Create a private copy for the native player check")?;
    let root = scratch.path();
    fs::create_dir(root.join(ASSETS))?;
    let mut stage = Stage {
        root,
        progress: Progress {
            phase: Phase::Stage,
            completed_files: 0,
            staged_bytes: 0,
        },
        report: &mut |_| Ok(()),
        buffer: vec![0; COPY_CHUNK],
        content: Vec::new(),
    };
    resume::visit_package(&package, &evidence.content, |entry, relative, file| {
        let metadata = file.metadata()?;
        ensure!(
            metadata.len() == entry.bytes,
            "Packaged file {} changed since export",
            entry.path
        );
        #[cfg(unix)]
        if entry.path == player_name {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                metadata.permissions().mode() & 0o111 != 0,
                "Restore execute permission to {player_name} on the target before checking the package"
            );
        }
        stage.copy(relative, file.take(entry.bytes.saturating_add(1)))?;
        ensure!(
            stage.content.last() == Some(entry),
            "Packaged file {} changed since export",
            entry.path
        );
        Ok(())
    })?;
    ensure!(
        stage.progress.completed_files == saved.files && stage.progress.staged_bytes == saved.bytes,
        "The assembly receipt disagrees about its package totals"
    );
    let player = root.join(player_name);
    let architecture = std::env::consts::ARCH;
    let header = player_for_architecture(&player, evidence.target, architecture)?
        .with_context(|| format!("The player cannot be checked on {architecture}. Run this check on a compatible architecture."))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&player, fs::Permissions::from_mode(0o700))?;
    }
    verify::package(
        root,
        command_for_header(&player, header, architecture)?,
        || Ok(()),
    )?;
    let validated_at = ReceiptTimestamp::now()?;
    ensure!(
        validated_at >= started_at,
        "The target clock moved backwards during validation"
    );
    Ok(NativeReceipt {
        version: VERSION,
        target: evidence.target,
        architecture: architecture.into(),
        assembly_blake3: expected.to_hex().to_string(),
        validation: Validation::NativePlayerCheck,
        started_at,
        validated_at,
    })
}

pub(super) fn returned_check(
    output: &Path,
    player: &Path,
    target: Target,
    assembly_blake3: String,
) -> NativeRunnerInfo {
    let mut info = NativeRunnerInfo {
        assembly_blake3,
        review: None,
    };
    info.review = match read_returned_check(output, player, target, &info.assembly_blake3) {
        Ok(Some(receipt)) => Some(NativeReview::Accepted(receipt)),
        Ok(None) => None,
        Err(error) => Some(NativeReview::Rejected(format!("{error:#}"))),
    };
    info
}

fn read_returned_check(
    output: &Path,
    player: &Path,
    target: Target,
    assembly_blake3: &str,
) -> Result<Option<NativeReceipt>> {
    let path = returned_path(output)?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) => ensure!(
            metadata.is_file() && path.canonicalize()? == path,
            "Native check receipt must be an ordinary file"
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Inspect native check receipt {}", path.display()));
        }
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .and_then(|file| {
            file.take((MAX_RETURNED_RECEIPT_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
        })
        .context("Read the native check receipt")?;
    ensure!(
        bytes.len() <= MAX_RETURNED_RECEIPT_BYTES,
        "Native check receipt is too large"
    );
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let receipt: NativeReceipt =
        serde_json::from_slice(json).context("Parse the native check receipt as UTF-8 JSON")?;
    ensure!(
        receipt.version == VERSION
            && receipt.target == target
            && player_for_architecture(player, target, &receipt.architecture)?.is_some()
            && receipt.assembly_blake3 == assembly_blake3
            && receipt.validation == Validation::NativePlayerCheck
            && receipt.started_at.valid()
            && receipt.validated_at.valid()
            && receipt.started_at <= receipt.validated_at,
        "Native check receipt does not match this package, target and player architecture"
    );
    Ok(Some(receipt))
}

fn returned_path(output: &Path) -> Result<PathBuf> {
    let mut name = output
        .file_name()
        .context("Package directory has no name")?
        .to_os_string();
    name.push(".native-check.json");
    Ok(output.with_file_name(name))
}

fn player_for_architecture(
    player: &Path,
    target: Target,
    architecture: &str,
) -> Result<Option<PlayerHeader>> {
    let header = inspect_player_header(player)?;
    let supported = match header {
        PlayerHeader::Binary {
            target: format,
            architecture: Some(player_architecture),
        } if format == target => player_architecture == architecture,
        PlayerHeader::UniversalMachO {
            architectures,
            native_format: true,
        } if target == Target::Macos && !architectures.is_empty() => {
            architectures.contains(architecture)
        }
        _ => bail!(
            "The package player has no recognized {} architecture",
            target.directory()
        ),
    };
    Ok(supported.then_some(header))
}

fn command_for_header(player: &Path, header: PlayerHeader, architecture: &str) -> Result<Command> {
    if matches!(header, PlayerHeader::UniversalMachO { .. }) {
        let arch_name = match architecture {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            "x86" => "i386",
            _ => bail!("The native runner cannot select a macOS {architecture} slice"),
        };
        let mut command = Command::new("/usr/bin/arch");
        // The default slice may differ from the runner's architecture under Rosetta.
        command
            .env_remove("ARCHPREFERENCE")
            .args(["-arch", arch_name])
            .arg(player);
        Ok(command)
    } else {
        Ok(Command::new(player))
    }
}

#[cfg(test)]
mod tests;
