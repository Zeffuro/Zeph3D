use std::{fs, path::Path};

use anyhow::Result;
use tempfile::tempdir;
use zeph_asset::{
    Asset, AssetId, AssetKind, Dependency, DependencyKind, FontAsset, content_hash, encode,
};

use super::super::{Changes, Index, JobProgress, scan, source};
use super::DependencyState;
use crate::editor::assets::starter_font_atlas;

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

#[test]
fn bundled_atlas_ignores_legacy_source_guessing_and_preserves_managed_diagnostics() -> Result<()> {
    let project = tempdir()?;
    let root = project.path();
    let atlas = Asset::decode(starter_font_atlas())?;
    let canonical = "assets/texture/shaped-ui-font.zasset";
    let moved = "assets/interface/font.zasset";
    let project_source = "source/shaped-ui-font.png";
    put(root, canonical, starter_font_atlas())?;
    let read = || {
        scan(
            root,
            &Index::default(),
            &Default::default(),
            &JobProgress::default(),
        )
    };

    let verify_bundled = |index: Index, path: &str| {
        let row = index.find(Path::new(path)).expect("indexed atlas");
        assert_eq!(index.cooked_row(&atlas.id), Some(row));
        assert!(index.primary_source(row).is_none());
        assert_eq!(index.problems[row], 0);
        let details: Vec<_> = index.dependency_rows(row).collect();
        assert_eq!(details.len(), 1);
        assert!(details[0].detail.state == DependencyState::Bundled);
        assert!(details[0].detail.path.is_none() && details[0].target.is_none());
    };
    verify_bundled(read()?, canonical);
    put(
        root,
        project_source,
        b"unrelated art with the same filename",
    )?;
    verify_bundled(read()?, canonical);
    fs::create_dir_all(root.join("assets/interface"))?;
    fs::rename(root.join(canonical), root.join(moved))?;
    verify_bundled(read()?, moved);

    let dependency = source_dep(source::path_id(Path::new(project_source))?, b"original art");
    let replacement = encode(
        &atlas.id,
        atlas.kind,
        atlas.schema_version,
        &[dependency],
        atlas.payload,
    )?;
    put(root, moved, &replacement)?;
    let verify_managed = |index: Index, state| {
        let row = index.find(Path::new(moved)).expect("indexed replacement");
        let details: Vec<_> = index.dependency_rows(row).collect();
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].role.label(), "Primary import source");
        assert!(details[0].detail.state == state);
        assert_eq!(
            details[0].detail.path.as_deref(),
            Some(Path::new(project_source))
        );
        assert_eq!(index.problems[row], 1);
    };
    verify_managed(read()?, DependencyState::Changed);
    fs::remove_file(root.join(project_source))?;
    verify_managed(read()?, DependencyState::Missing);
    Ok(())
}

#[test]
fn cooked_font_metadata_survives_missing_import_source_but_ignores_corrupt_container() -> Result<()>
{
    let project = tempdir()?;
    let root = project.path();
    let path = "assets/font/fixture.zasset";
    let source_path = "source/fixture.ttf";
    let face = include_bytes!("../../../../../fonts/AtkinsonHyperlegible-Regular.ttf");
    let dependency = source_dep(source::path_id(Path::new(source_path))?, face);
    let atlas = Asset::decode(starter_font_atlas())?;
    let id = AssetId::parse("font/fixture")?;
    let mut cooked = FontAsset::encode(&id, &[dependency], face, atlas.payload)?;
    put(root, path, &cooked)?;
    put(root, source_path, face)?;

    let read =
        |previous: &Index| scan(root, previous, &Default::default(), &JobProgress::default());
    let original = read(&Index::default())?;
    let asset_row = original.find(Path::new(path)).unwrap();
    let source_row = original.find(Path::new(source_path)).unwrap();
    let indexed_font = &original.files[asset_row];
    let font = indexed_font.font_metadata.as_ref().unwrap();
    assert_eq!(font.family.as_deref(), Some("Atkinson Hyperlegible"));
    assert_eq!(
        font.license_url.as_deref(),
        Some("https://scripts.sil.org/OFL")
    );
    assert!(original.files[source_row].font_metadata.is_none());
    assert!(
        original
            .dependency_rows(asset_row)
            .next()
            .unwrap()
            .detail
            .state
            == DependencyState::Current
    );

    fs::remove_file(root.join(source_path))?;
    let missing = read(&original)?;
    let row = missing.find(Path::new(path)).unwrap();
    assert!(std::sync::Arc::ptr_eq(indexed_font, &missing.files[row]));
    assert!(missing.dependency_rows(row).next().unwrap().detail.state == DependencyState::Missing);

    *cooked.last_mut().unwrap() ^= 1;
    put(root, path, &cooked)?;
    let corrupt = scan(
        root,
        &missing,
        &Changes::rearm_assets(),
        &JobProgress::default(),
    )?;
    let file = &corrupt.files[corrupt.find(Path::new(path)).unwrap()];
    assert!(file.font_metadata.is_none());
    assert_eq!(file.error.as_deref(), Some("asset content hash mismatch"));
    Ok(())
}

#[test]
fn bind_clips_snapshot_does_not_claim_a_live_reimport_source() -> Result<()> {
    let project = tempdir()?;
    let root = project.path();
    let prefix = zeph_asset::SkinAsset::BOUND_CLIP_PROVENANCE_PREFIX;
    let dep = source_dep(AssetId::parse(format!("{prefix}rig/document"))?, b"donor");
    let id = AssetId::parse("anim/character-clips")?;
    let path = "assets/anim/character-clips.zasset";
    put(
        root,
        path,
        &encode(&id, AssetKind::Animation, 4, &[dep], b"index fixture")?,
    )?;
    put(root, "source/donor.glb", b"donor")?;
    let index = scan(
        root,
        &Index::default(),
        &Default::default(),
        &JobProgress::default(),
    )?;
    let row = index.find(Path::new(path)).unwrap();
    let dependency = index.dependency_rows(row).next().unwrap();
    assert!(dependency.detail.state == DependencyState::Snapshot);
    assert!(index.primary_source(row).is_none());
    assert!(dependency.target.is_none() && dependency.detail.path.is_none());
    assert_eq!(index.problems[row], 0);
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
