use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use super::{
    ASSETS, ContentFile, Delivery, Evidence, MANIFEST, Mode, NvidiaExport, PACKAGE_RECEIPT,
    Preparation, Progress, Receipt, Request, Validation, build_delivery, existing_output_directory,
    file_hash, is_link, native_runner, output_path, project_file, receipt::SavedRecord,
    validate_standalone,
};

pub(super) fn verify_launch(receipt: &Receipt) -> Result<PathBuf> {
    ensure!(
        receipt.evidence.target.local(),
        "This package targets a different operating system"
    );
    let output = receipt.output.as_deref().context("No installed package")?;
    let (assembly_len, assembly_blake3) = receipt
        .assembly
        .as_ref()
        .context("No installed assembly receipt")?;
    let relative = Path::new(receipt.evidence.target.player_name());
    ensure!(
        receipt.player.as_deref() == Some(output.join(relative).as_path()),
        "The export receipt does not identify the bundled player"
    );
    let output = existing_output_directory(output)?
        .with_context(|| format!("No package at {}", output.display()))?;
    ensure!(
        assembly_matches(&output, *assembly_len, assembly_blake3)?,
        "The assembly receipt changed since export"
    );
    verify_package_content(&output, &receipt.evidence, receipt.files, receipt.bytes)?;
    let player = project_file(&output, relative)?;
    ensure!(
        assembly_matches(&output, *assembly_len, assembly_blake3)?,
        "The assembly receipt changed during launch verification"
    );
    Ok(player)
}

fn assembly_matches(output: &Path, bytes: u64, blake3: &str) -> Result<bool> {
    let file = File::open(assembly_path(output)?)?;
    Ok(file.metadata()?.len() == bytes && file_hash(file.take(bytes.saturating_add(1)))? == blake3)
}

pub(super) fn verify_existing(
    request: Request<'_>,
    nvidia: NvidiaExport<'_>,
    delivery: Delivery<'_>,
    output: &Path,
    verify: bool,
    check_project: impl FnOnce(&[ContentFile]) -> Result<()>,
    mut on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    let output = output_path(output, true)?;
    let receipt = assembly_bytes(&output)?;
    let saved: SavedRecord =
        serde_json::from_slice(&receipt).context("Read the prior export receipt")?;
    let validation = Validation::requested(delivery.target, verify)?;
    ensure!(
        saved.evidence.validation == validation,
        "The existing package was made from different inputs, profile or validation. Export to a new folder for this validation level."
    );
    let player_name = delivery.target.player_name();
    let profile = delivery
        .profile
        .unwrap_or(if verify { "checked" } else { "standalone" });
    let mut last_progress = None;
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
        Preparation::Resume,
        check_project,
        |progress| {
            last_progress = Some(progress);
            on_progress(progress)
        },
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
    if validation == Validation::RequiresNativeRunner {
        ensure!(
            evidence.source_player_hash_verified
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
            && previous_inputs.eq(fresh_inputs),
        "The existing package was made from different inputs, profile or validation"
    );
    ensure!(
        evidence.source_player_hash_verified == fresh.evidence.source_player_hash_verified,
        "The profile's player hash requirement changed. Export to a new folder."
    );
    let manifest = evidence
        .content
        .iter()
        .find(|entry| entry.path == MANIFEST)
        .context("The package manifest is missing from the export receipt")?;
    let relative = Path::new(MANIFEST);
    verify_file(
        manifest,
        relative,
        &File::open(project_file(&output, relative)?)?,
    )?;
    verify_paths(&output, &mut expected_paths(&evidence.content)?)?;
    validate_standalone(&output)?;
    on_progress(last_progress.expect("delivery reported progress"))?;
    verify_package_content(&output, &evidence, saved.files, saved.bytes)?;
    ensure!(
        assembly_bytes(&output)? == receipt,
        "The assembly receipt changed during resume"
    );
    let player = output.join(player_name);
    let assembly_blake3 = blake3::hash(&receipt).to_hex().to_string();
    let native_runner = (validation == Validation::RequiresNativeRunner).then(|| {
        Box::new(native_runner::returned_check(
            &output,
            &player,
            evidence.target,
            assembly_blake3.clone(),
        ))
    });
    evidence.resumed = true;
    Ok(Receipt {
        output: Some(output),
        player: Some(player),
        previous_output: None,
        files: saved.files,
        bytes: saved.bytes,
        checked_player: validation == Validation::NativePlayerCheck,
        manifest_hash: saved.manifest_hash,
        evidence,
        native_runner,
        nvidia: fresh.nvidia,
        assembly: Some((receipt.len() as u64, assembly_blake3)),
    })
}

fn verify_package_content(
    root: &Path,
    evidence: &Evidence,
    files: usize,
    bytes: u64,
) -> Result<()> {
    let mut actual_bytes = 0u64;
    visit_package(root, &evidence.content, |entry, relative, file| {
        let metadata = verify_file(entry, relative, &file)?;
        #[cfg(unix)]
        if entry.path == evidence.target.player_name() && evidence.target.local() {
            let player = root.join(relative);
            zeph_fs::check_executable_access(&file, &player).with_context(|| {
                format!(
                    "Packaged player {} is no longer executable. Restore its execute permissions or export a fresh package.",
                    player.display()
                )
            })?;
        }
        actual_bytes = actual_bytes
            .checked_add(metadata.len())
            .context("Package byte total is too large")?;
        Ok(())
    })?;
    ensure!(
        files == evidence.content.len() && bytes == actual_bytes,
        "The assembly receipt disagrees about its package totals"
    );
    Ok(())
}

fn verify_file(entry: &ContentFile, relative: &Path, file: &File) -> Result<fs::Metadata> {
    let metadata = file.metadata()?;
    ensure!(
        metadata.len() == entry.bytes
            && file_hash(file.take(entry.bytes.saturating_add(1)))? == entry.blake3,
        "Packaged file {} changed since export",
        relative.display()
    );
    Ok(metadata)
}

pub(super) fn assembly_bytes(root: &Path) -> Result<Vec<u8>> {
    zeph_asset::read_file(&assembly_path(root)?).context("Read the assembly receipt")
}

fn assembly_path(root: &Path) -> Result<PathBuf> {
    project_file(root, Path::new(PACKAGE_RECEIPT))
}

pub(super) fn visit_package(
    root: &Path,
    content: &[ContentFile],
    mut visit: impl FnMut(&ContentFile, &Path, File) -> Result<()>,
) -> Result<()> {
    let mut expected = expected_paths(content)?;
    for entry in content {
        let relative = Path::new(&entry.path);
        visit(entry, relative, File::open(project_file(root, relative)?)?)?;
    }
    verify_paths(root, &mut expected)
}

fn expected_paths(content: &[ContentFile]) -> Result<BTreeSet<PathBuf>> {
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
    }
    ensure!(
        expected.contains(Path::new(MANIFEST)),
        "The package manifest is missing from the export receipt"
    );
    Ok(expected)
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
            let metadata = entry.metadata()?;
            ensure!(
                !is_link(&metadata),
                "Unexpected package entry {}",
                relative.display()
            );
            if metadata.is_dir() {
                ensure!(
                    relative == Path::new(ASSETS)
                        || expected.iter().any(|file| file.starts_with(relative)),
                    "Unexpected package directory {}",
                    relative.display()
                );
                pending.push(path);
            } else {
                ensure!(
                    metadata.is_file() && expected.remove(relative),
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
