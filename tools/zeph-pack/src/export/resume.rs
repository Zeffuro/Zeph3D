#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use super::{
    ASSETS, ContentFile, Delivery, MANIFEST, Mode, NvidiaExport, PACKAGE_RECEIPT, Progress,
    Receipt, Request, Validation, build_delivery, file_hash, native_runner, output_path,
    project_file, receipt::SavedRecord,
};

pub(super) fn verify_existing(
    request: Request<'_>,
    nvidia: NvidiaExport<'_>,
    delivery: Delivery<'_>,
    output: &Path,
    verify: bool,
    on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    let output = output_path(output, true)?;
    ensure!(
        output.is_dir() && output.canonicalize()? == output,
        "Resume requires an ordinary package directory"
    );
    let receipt = assembly_bytes(&output)?;
    let saved: SavedRecord =
        serde_json::from_slice(&receipt).context("Read the prior export receipt")?;
    let player_name = delivery.target.player_name();
    let profile = delivery
        .profile
        .unwrap_or(if verify { "checked" } else { "standalone" });
    let fresh = build_delivery(
        Request {
            mode: Mode::Preflight,
            ..request
        },
        nvidia,
        Delivery {
            profile: Some(profile),
            resume: false,
            ..delivery
        },
        saved.evidence.validation != Validation::RequiresNativeRunner,
        on_progress,
    )?;
    let mut evidence = saved.evidence;
    let player_entry = evidence
        .content
        .iter()
        .find(|entry| entry.path == player_name)
        .context("The existing package receipt has no player")?;
    ensure!(
        player_entry.blake3 == evidence.player_blake3,
        "The existing package receipt disagrees about its player"
    );
    if !delivery.target.local() || evidence.validation == Validation::RequiresNativeRunner {
        ensure!(
            evidence.validation == Validation::RequiresNativeRunner
                && evidence.source_player_hash_verified
                && evidence.player_blake3 == evidence.player_source_blake3,
            "The existing package player does not match the verified cross-target artifact"
        );
    }
    ensure!(
        evidence.player_blake3 == fresh.evidence.player_blake3,
        "The existing package player does not match the expected bundle from the selected player and branding"
    );
    let previous_inputs = evidence
        .content
        .iter()
        .filter(|entry| entry.path != player_name);
    let fresh_inputs = fresh
        .evidence
        .content
        .iter()
        .filter(|entry| entry.path != player_name);
    ensure!(
        evidence.version == 1
            && evidence.target == fresh.evidence.target
            && saved.manifest_hash == fresh.manifest_hash
            && evidence.profile_blake3 == fresh.evidence.profile_blake3
            && evidence.player_source_blake3 == fresh.evidence.player_source_blake3
            && previous_inputs.eq(fresh_inputs)
            && (!verify || evidence.validation == Validation::NativePlayerCheck),
        "The existing package was made from different inputs, profile or validation"
    );
    visit_package(&output, &evidence.content, |entry, relative, file| {
        let metadata = file.metadata()?;
        ensure!(
            metadata.len() == entry.bytes
                && file_hash(file.take(entry.bytes.saturating_add(1)))? == entry.blake3,
            "Packaged file {} changed since export",
            relative.display()
        );
        #[cfg(unix)]
        if entry.path == player_name && delivery.target.local() {
            ensure!(
                metadata.permissions().mode() & 0o111 != 0,
                "Packaged player {} is no longer executable. Restore its execute permissions or export a fresh package.",
                relative.display()
            );
        }
        Ok(())
    })?;
    let player = output.join(player_name);
    let native_runner = (evidence.validation == Validation::RequiresNativeRunner).then(|| {
        Box::new(native_runner::returned_check(
            &output,
            &player,
            evidence.target,
            blake3::hash(&receipt).to_hex().to_string(),
        ))
    });
    evidence.resumed = true;
    Ok(Receipt {
        output: Some(output),
        player: Some(player),
        previous_output: None,
        files: saved.files,
        bytes: saved.bytes,
        checked_player: evidence.validation == Validation::NativePlayerCheck,
        manifest_hash: saved.manifest_hash,
        evidence,
        native_runner,
        nvidia: fresh.nvidia,
    })
}

pub(super) fn assembly_bytes(root: &Path) -> Result<Vec<u8>> {
    let receipt = project_file(root, Path::new(PACKAGE_RECEIPT))?;
    zeph_asset::read_file(&receipt).context("Read the assembly receipt")
}

pub(super) fn visit_package(
    root: &Path,
    content: &[ContentFile],
    mut visit: impl FnMut(&ContentFile, &Path, File) -> Result<()>,
) -> Result<()> {
    let mut expected = BTreeSet::from([PathBuf::from(PACKAGE_RECEIPT)]);
    for entry in content {
        let relative = Path::new(&entry.path);
        ensure!(
            !relative.as_os_str().is_empty()
                && relative.is_relative()
                && relative
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
                && expected.insert(relative.to_path_buf()),
            "Invalid or repeated path in export receipt"
        );
        visit(entry, relative, File::open(project_file(root, relative)?)?)?;
    }
    ensure!(
        expected.contains(Path::new(MANIFEST)),
        "The package manifest is missing from the export receipt"
    );
    verify_paths(root, &mut expected)
}

fn verify_paths(root: &Path, expected: &mut BTreeSet<PathBuf>) -> Result<()> {
    let assets = root.join(ASSETS);
    ensure!(
        assets.is_dir() && assets.canonicalize()? == assets,
        "The package assets directory must be an ordinary directory"
    );
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let relative = path.strip_prefix(root)?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                ensure!(
                    relative == Path::new(ASSETS)
                        || expected.iter().any(|file| file.starts_with(relative)),
                    "Unexpected package directory {}",
                    relative.display()
                );
                pending.push(path);
            } else {
                ensure!(
                    kind.is_file() && expected.remove(relative),
                    "Unexpected package entry {}",
                    relative.display()
                );
            }
        }
    }
    ensure!(
        expected.is_empty(),
        "Existing package is missing expected files"
    );
    Ok(())
}
