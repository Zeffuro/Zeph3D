use std::{fs, path::Path};

use anyhow::Result;
use tempfile::tempdir;
use zeph_asset::{Asset, AssetId, AssetKind, Dependency, DependencyKind, content_hash, encode};

use super::super::{Index, JobProgress, scan, source};

#[test]
fn dependency_rows_explain_managed_inputs_and_resolved_targets() -> Result<()> {
    let project = tempdir()?;
    let root = project.path();
    let document_path = "source/mesh.gltf";
    let document = br#"{
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": 3, "uri": "shared.bin"}, {"byteLength": 6, "uri": "old.bin"}],
        "images": [{"uri": "shared.bin"}, {"uri": "missing.png"}]
    }"#;
    put(root, document_path, document)?;
    put(root, "source/shared.bin", b"xyz")?;
    put(root, "source/renamed.bin", b"buffer")?;
    put(root, "source/copy-one.bin", b"duplicates")?;
    put(root, "source/copy-two.bin", b"duplicates")?;

    let generated_id = AssetId::parse(format!("texture/gltf/{}", "a".repeat(64)))?;
    let generated = encode(&generated_id, AssetKind::Texture, 1, &[], b"generated")?;
    let generated_path = "assets/moved.zasset";
    put(root, generated_path, &generated)?;
    let wrong_asset = encode(
        &AssetId::parse("texture/other")?,
        AssetKind::Texture,
        1,
        &[],
        b"conflicting",
    )?;
    let conflict_path = "assets/texture/conflict.zasset";
    put(root, conflict_path, &wrong_asset)?;

    let missing_image = source::input_path_id(Path::new("source/missing.png"))?;
    let cases = [
        (
            source_dep(source::path_id(Path::new(document_path))?, document),
            "Primary import source",
            "Current",
            Some(document_path),
            Some(document_path),
        ),
        (
            source_dep(
                source::input_path_id(Path::new("source/shared.bin"))?,
                b"xyz",
            ),
            "External glTF buffer and image",
            "Current",
            Some("source/shared.bin"),
            Some("source/shared.bin"),
        ),
        (
            source_dep(
                source::input_path_id(Path::new("source/old.bin"))?,
                b"buffer",
            ),
            "External glTF buffer",
            "Current",
            Some("source/renamed.bin"),
            Some("source/renamed.bin"),
        ),
        (
            source_dep(missing_image.clone(), b"image"),
            "External glTF image",
            "Missing",
            Some("source/missing.png"),
            None,
        ),
        (
            source_dep(AssetId::parse("source/generic")?, b"duplicates"),
            "Source dependency",
            "Ambiguous",
            None,
            None,
        ),
        (
            Dependency {
                id: generated_id,
                kind: DependencyKind::Asset,
                hash: Asset::decode(&generated)?.hash,
            },
            "Generated material texture",
            "Current",
            Some(generated_path),
            Some(generated_path),
        ),
        (
            Dependency {
                id: AssetId::parse("texture/conflict")?,
                kind: DependencyKind::Asset,
                hash: Asset::decode(&wrong_asset)?.hash,
            },
            "Cooked dependency",
            "Invalid",
            Some(conflict_path),
            Some(conflict_path),
        ),
    ];

    let dependencies = cases.each_ref().map(|(dependency, ..)| dependency.clone());
    let (index, mesh) = scan_mesh(root, &dependencies)?;
    assert_eq!(index.dependency_rows(mesh).count(), cases.len());
    for (dependency, role, state, path, target_path) in cases {
        let row = index
            .dependency_rows(mesh)
            .find(|row| row.detail.id == &dependency.id)
            .unwrap();
        assert_eq!(row.role.label(), role, "{}", dependency.id);
        assert_eq!(row.detail.state.label(), state, "{}", dependency.id);
        assert_eq!(row.detail.path.as_deref(), path.map(Path::new));
        assert_eq!(
            row.target.map(|target| index.files[target].path.as_path()),
            target_path.map(Path::new)
        );
    }

    let missing = index
        .detail(mesh)
        .find(|detail| detail.id == &missing_image)
        .unwrap();
    assert_eq!(
        serde_json::to_value(missing)?,
        serde_json::json!({
            "id": missing_image.as_str(),
            "source": true,
            "state": "missing",
            "path": "source/missing.png",
        })
    );
    Ok(())
}

#[test]
fn dependency_rows_keep_legacy_roles_when_primary_is_missing() -> Result<()> {
    let project = tempdir()?;
    let doc_id = source::legacy_id(&AssetId::parse("mesh/fixture")?, true);
    let buffer_id = doc_id.replace("document", "buffer-0");
    let image_id = doc_id.replace("document", "image-0");
    let cases = [
        (&doc_id, "Primary import source"),
        (&buffer_id, "External glTF buffer"),
        (&image_id, "External glTF image"),
    ];
    let dependencies = cases
        .iter()
        .map(|(id, _)| Ok(source_dep(AssetId::parse(id.as_str())?, b"missing")))
        .collect::<Result<Vec<_>>>()?;
    let (index, mesh) = scan_mesh(project.path(), &dependencies)?;
    assert_eq!(index.dependency_rows(mesh).count(), cases.len());
    for (id, role) in cases {
        let row = index
            .dependency_rows(mesh)
            .find(|row| row.detail.id.as_str() == id.as_str())
            .unwrap();
        assert_eq!(row.role.label(), role);
        assert_eq!(row.detail.state.label(), "Missing");
        assert_eq!(row.detail.path, None);
        assert_eq!(row.target, None);
    }
    Ok(())
}

fn source_dep(id: AssetId, bytes: &[u8]) -> Dependency {
    Dependency {
        id,
        kind: DependencyKind::Source,
        hash: content_hash(bytes),
    }
}

fn scan_mesh(root: &Path, dependencies: &[Dependency]) -> Result<(Index, usize)> {
    let mesh = AssetId::parse("mesh/fixture")?;
    let path = "assets/mesh/fixture.zasset";
    let bytes = encode(&mesh, AssetKind::Mesh, 1, dependencies, b"index fixture")?;
    put(root, path, &bytes)?;
    let index = scan(
        root,
        &Index::default(),
        &Default::default(),
        &JobProgress::default(),
    )?;
    let row = index.find(Path::new(path)).unwrap();
    Ok((index, row))
}

fn put(root: &Path, path: &str, bytes: &[u8]) -> Result<()> {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, bytes)?;
    Ok(())
}
