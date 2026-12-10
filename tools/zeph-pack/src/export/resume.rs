use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use super::{
    ASSETS, ContentFile, Delivery, MANIFEST, Mode, NvidiaExport, PACKAGE_RECEIPT, Preparation,
    Progress, Receipt, Request, Validation, build_delivery, file_hash, is_link, native_runner,
    output_path, project_file, receipt::SavedRecord, validate_standalone,
};

pub(super) fn verify_existing(
    request: Request<'_>,
    nvidia: NvidiaExport<'_>,
    delivery: Delivery<'_>,
    output: &Path,
    verify: bool,
    mut on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    let output = output_path(output, true)?;
    let receipt = assembly_bytes(&output)?;
    let saved: SavedRecord =
        serde_json::from_slice(&receipt).context("Read the prior export receipt")?;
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
        Preparation::Resume {
            brand_player: saved.evidence.validation != Validation::RequiresNativeRunner,
        },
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
    let files = evidence.content.len();
    let mut bytes = 0u64;
    visit_package(&output, &evidence.content, |entry, relative, file| {
        let metadata = verify_file(entry, relative, &file)?;
        #[cfg(unix)]
        if entry.path == player_name && delivery.target.local() {
            let player = output.join(relative);
            zeph_fs::check_executable_access(&file, &player).with_context(|| {
                format!(
                    "Packaged player {} is no longer executable. Restore its execute permissions or export a fresh package.",
                    player.display()
                )
            })?;
        }
        bytes = bytes
            .checked_add(metadata.len())
            .context("Package byte total is too large")?;
        Ok(())
    })?;
    ensure!(
        files == saved.files && bytes == saved.bytes,
        "The assembly receipt disagrees about its package totals"
    );
    ensure!(
        assembly_bytes(&output)? == receipt,
        "The assembly receipt changed during resume"
    );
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
        files,
        bytes,
        checked_player: evidence.validation == Validation::NativePlayerCheck,
        manifest_hash: saved.manifest_hash,
        evidence,
        native_runner,
        nvidia: fresh.nvidia,
    })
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
    let receipt = project_file(root, Path::new(PACKAGE_RECEIPT))?;
    zeph_asset::read_file(&receipt).context("Read the assembly receipt")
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
