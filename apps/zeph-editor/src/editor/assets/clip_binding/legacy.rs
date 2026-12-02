use std::{collections::BTreeSet, io::Write, path::Path, process::Command};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;
use zeph_asset::{Asset, AssetKind, DependencyKind, SkinAsset, content_hash, encode, read_file};

use super::{JobProgress, import};
use crate::editor::assets::{jobs::check_regular, source};

const RESTORE: &str = "Restore the original character glTF or GLB and its inputs under the project's source folder, then refresh Assets.";

pub(super) fn write_target(
    scratch: &Path,
    output: &Path,
    original: &Asset<'_>,
    skin: SkinAsset,
    source: Option<&Path>,
    cooker: &Path,
    progress: &JobProgress,
) -> Result<()> {
    let root = scratch.parent().context("Missing project root")?;
    let input = source
        .filter(|path| source::is_gltf(path))
        .context(RESTORE)?;
    let relative = input.strip_prefix(root).context(RESTORE)?;
    let relative = source::portable_path(relative).context(RESTORE)?;
    check_regular(input).context(RESTORE)?;
    let document = read_file(input).context(RESTORE)?;
    let legacy_id = source::legacy_id(&original.id, true);
    let primary_id = source::path_id(&relative).ok();
    let current_hash = content_hash(&document);
    ensure!(
        original.dependencies.iter().any(|dependency| {
            dependency.kind == DependencyKind::Source
                && (dependency.id.as_str() == legacy_id
                    || primary_id.as_ref() == Some(&dependency.id))
                && dependency.hash == current_hash
        }),
        "{RESTORE} The managed character file has changed since import."
    );

    let candidate = scratch.join("legacy-source.zasset");
    let mut command = Command::new(cooker);
    command
        .arg("anim")
        .arg(input)
        .arg(original.id.as_str())
        .arg(&candidate);
    import::run_cooker(&mut command, scratch, progress).context(RESTORE)?;
    let bytes = read_file(&candidate)?;
    let candidate = Asset::decode(&bytes)?;
    verify_sources(original, &candidate, root, &relative, &document, progress).context(RESTORE)?;
    let recovered = recover(original, skin, &candidate)?;
    progress.check()?;
    let bytes = encode(
        &original.id,
        original.kind,
        recovered.schema_version(),
        &original.dependencies,
        &recovered.encode_payload(),
    )?;
    let mut file = NamedTempFile::new_in(scratch)?;
    file.write_all(&bytes)?;
    file.persist_noclobber(output)?;
    Ok(())
}

fn verify_sources(
    original: &Asset<'_>,
    candidate: &Asset<'_>,
    root: &Path,
    relative: &Path,
    document: &[u8],
    progress: &JobProgress,
) -> Result<()> {
    let legacy_primary = source::legacy_id(&original.id, true);
    let prefix = legacy_primary
        .strip_suffix("document")
        .expect("glTF source ID");
    let used_paths = source::gltf_paths(relative, document)?;
    let expected_buffers = used_paths
        .iter()
        .filter(|(kind, _)| matches!(kind, source::GltfInput::Buffer(_)))
        .count();
    let mut verified_buffers = 0;
    let mut matched = BTreeSet::new();
    let mut saw_document = false;
    for dependency in &candidate.dependencies {
        progress.check()?;
        ensure!(
            dependency.kind == DependencyKind::Source,
            "Unexpected legacy cook dependency"
        );
        let path_id = if dependency.id.as_str() == legacy_primary {
            ensure!(
                dependency.hash == content_hash(document),
                "The managed document changed while cooking"
            );
            saw_document = true;
            source::path_id(relative).ok()
        } else {
            let kind = dependency
                .id
                .as_str()
                .strip_prefix(prefix)
                .and_then(source::GltfInput::from_suffix)
                .context("Unexpected legacy glTF dependency")?;
            if matches!(kind, source::GltfInput::Buffer(_)) {
                verified_buffers += 1;
            }
            let (_, path) = used_paths
                .iter()
                .find(|(input, _)| *input == kind)
                .context("The glTF document no longer references a recorded input")?;
            let portable = source::portable_path(path)?;
            let path = root.join(&portable);
            check_regular(&path)?;
            ensure!(
                source::fingerprint(&path, progress)? == dependency.hash,
                "The glTF input {} changed while cooking",
                portable.display()
            );
            source::input_path_id(&portable).ok()
        };
        let recorded = original
            .dependencies
            .iter()
            .find(|recorded| {
                recorded.kind == DependencyKind::Source
                    && (recorded.id == dependency.id || path_id.as_ref() == Some(&recorded.id))
                    && recorded.hash == dependency.hash
            })
            .context("The recooked dependency hashes differ from the saved character")?;
        matched.insert(&recorded.id);
    }
    ensure!(
        saw_document
            && verified_buffers == expected_buffers
            && matched.len()
                == original
                    .dependencies
                    .iter()
                    .filter(|dependency| dependency.kind == DependencyKind::Source)
                    .count(),
        "The recooked source inputs differ from the saved character"
    );
    Ok(())
}

fn recover(original: &Asset<'_>, skin: SkinAsset, candidate: &Asset<'_>) -> Result<SkinAsset> {
    ensure!(
        original.id == candidate.id && candidate.kind == AssetKind::Animation,
        "The cooker returned a different character asset"
    );
    let current = SkinAsset::decode(candidate)?;
    let names = (0..current.joints().len())
        .map(|index| current.joint_name(index).map(str::to_owned))
        .collect();
    let recovered = skin
        .with_joint_names(names)
        .context("Reimport the character with the current cooker before adding clips")?;
    ensure!(
        current == recovered,
        "The current import differs from the saved character asset. Reimport the character, refresh Assets, and try again."
    );
    ensure!(
        recovered.schema_version() == SkinAsset::JOINT_NAMES_SCHEMA_VERSION,
        "The original character has no named joints. Re-export it with unique joint names."
    );
    Ok(recovered)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use zeph_asset::{
        AnimationClip, AssetId, ContentHash, Dependency, JointTransform, MeshMaterial, MeshVertex,
        SkeletonJoint, SkinVertex,
    };

    use super::*;

    fn basic_skin(raised: bool) -> Result<SkinAsset> {
        let vertices = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
            .into_iter()
            .map(|mut position| {
                position[2] = if raised { 0.25 } else { 0.0 };
                SkinVertex {
                    vertex: MeshVertex {
                        position,
                        normal: [0.0, 0.0, 1.0],
                        uv: [0.0; 2],
                        color: [1.0; 4],
                    },
                    joints: [0; 4],
                    weights: [1.0, 0.0, 0.0, 0.0],
                }
            })
            .collect();
        SkinAsset::new_imported(
            vec![SkeletonJoint {
                parent: None,
                rest: JointTransform::default(),
            }],
            vec![AnimationClip {
                duration: 1.0,
                tracks: vec![Vec::new()],
            }],
            vertices,
            vec![0, 1, 2],
            MeshMaterial::default(),
            vec![glam::Mat4::IDENTITY.to_cols_array_2d()],
            vec!["Idle".into()],
        )
    }

    fn cooked(id: &AssetId, skin: &SkinAsset, dependencies: &[Dependency]) -> Result<Vec<u8>> {
        encode(
            id,
            AssetKind::Animation,
            skin.schema_version(),
            dependencies,
            &skin.encode_payload(),
        )
    }

    #[test]
    fn legacy_clip_recovery_requires_matching_saved_skin_contents() -> Result<()> {
        let id = AssetId::parse("anim/legacy")?;
        let original = cooked(&id, &basic_skin(false)?, &[])?;
        let original = Asset::decode(&original)?;
        assert_eq!(original.schema_version, SkinAsset::IMPORTED_SCHEMA_VERSION);
        let named = basic_skin(false)?.with_joint_names(vec![Some("Root".into())])?;
        let candidate = cooked(&id, &named, &[])?;
        let candidate = Asset::decode(&candidate)?;
        let recovered = recover(&original, SkinAsset::decode(&original)?, &candidate)?;
        assert_eq!(recovered, named);
        assert_eq!(recovered.joint_name(0), Some("Root"));

        let changed = basic_skin(true)?.with_joint_names(vec![Some("Root".into())])?;
        let changed = cooked(&id, &changed, &[])?;
        let changed = Asset::decode(&changed)?;
        let error = recover(&original, SkinAsset::decode(&original)?, &changed).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("differs from the saved character")
        );
        Ok(())
    }

    fn dependency(id: AssetId, hash: ContentHash) -> Dependency {
        Dependency {
            kind: DependencyKind::Source,
            id,
            hash,
        }
    }

    fn with_sources<'a>(id: &AssetId, dependencies: Vec<Dependency>) -> Asset<'a> {
        Asset {
            id: id.clone(),
            kind: AssetKind::Animation,
            schema_version: 2,
            hash: [0; 32],
            dependencies,
            payload: &[],
        }
    }

    #[test]
    fn legacy_clip_recovery_requires_matching_managed_document_and_external_inputs() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let binding = Path::new("source/character.gltf");
        let buffer = PathBuf::from("source/shape.bin");
        fs::create_dir(root.join("source"))?;
        let document =
            br#"{"asset":{"version":"2.0"},"buffers":[{"uri":"shape.bin","byteLength":4}]}"#;
        fs::write(root.join(binding), document)?;
        fs::write(root.join(&buffer), b"same")?;
        let id = AssetId::parse("anim/legacy")?;
        let legacy = source::legacy_id(&id, true);
        let legacy_input = format!("{}buffer-0", legacy.strip_suffix("document").unwrap());
        let candidate = with_sources(
            &id,
            vec![
                dependency(AssetId::parse(legacy)?, content_hash(document)),
                dependency(AssetId::parse(legacy_input)?, content_hash(b"same")),
            ],
        );
        let current = with_sources(
            &id,
            vec![
                dependency(source::path_id(binding)?, content_hash(document)),
                dependency(source::input_path_id(&buffer)?, content_hash(b"same")),
            ],
        );
        let progress = JobProgress::default();
        for original in [&candidate, &current] {
            verify_sources(original, &candidate, &root, binding, document, &progress)?;
        }

        let mut changed_document = document.to_vec();
        changed_document.push(b' ');
        let error = verify_sources(
            &current,
            &candidate,
            &root,
            binding,
            &changed_document,
            &progress,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("managed document changed while cooking"));
        fs::write(root.join(&buffer), b"diff")?;
        let error =
            verify_sources(&current, &candidate, &root, binding, document, &progress).unwrap_err();
        assert!(format!("{error:#}").contains("changed while cooking"));
        let mut changed_candidate = candidate;
        changed_candidate.dependencies[1].hash = content_hash(b"diff");
        let error = verify_sources(
            &current,
            &changed_candidate,
            &root,
            binding,
            document,
            &progress,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("hashes differ from the saved character"));
        Ok(())
    }
}
