use std::fs;

use zeph_asset::{Asset, AssetKind, Dependency, content_hash, encode};

use super::*;
use crate::editor::assets::source;

const PNG: &[u8] =
    include_bytes!("../../../../../../../projects/showcase/source/swatch-base-color.png");

fn plan_changed(index: &Index) -> ChangedPlan {
    review_sources(index).plan
}

#[test]
fn source_reimport_review_identifies_a_broken_model_and_keeps_other_edits_available() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("source"))?;
    let broken = Path::new("source/broken.gltf");
    fs::write(root.join(broken), "unfinished glTF")?;
    fs::write(root.join("source/unreferenced.gltf"), "unrelated")?;
    fs::write(root.join("source/edited.png"), PNG)?;
    fs::write(root.join("source/vertices.bin"), b"modified mesh buffer")?;
    let cooked = write_asset(
        root,
        "mesh/model",
        "source/broken.gltf",
        Some("source/vertices.bin"),
    )?;
    write_asset(root, "mesh/copy", "source/broken.gltf", None)?;
    write_asset(root, "texture/tint", "source/edited.png", None)?;
    let original = fs::read(&cooked)?;
    let index = scan(root)?;
    let review = review_sources(&index);
    let [(path, reason)] = review.invalid_sources.as_slice() else {
        anyhow::bail!("expected one broken source shared between the two models");
    };
    assert_eq!(path, broken);
    assert!(!reason.is_empty());
    assert_eq!(review.plan.assets.len(), 1);
    assert_eq!(review.plan.source_count, 1);
    assert_eq!(review.plan.assets[0].id.as_str(), "texture/tint");
    let error = super::super::stage(
        root,
        &index,
        super::super::ReimportRequest {
            source: broken.into(),
            cooker: None,
            recook_current: false,
        },
        &JobProgress::default(),
    )
    .err()
    .expect("broken source should be diagnosed");
    assert!(error.to_string().contains("broken.gltf") && error.to_string().contains(reason));
    if let Some(cooker) = std::env::var_os("ZEPH_TEST_COOKER") {
        let staged = stage_changed(
            root,
            &index,
            review.plan,
            Some(cooker.into()),
            &JobProgress::default(),
        )?;
        assert_eq!(staged.install()?.assets, [AssetId::parse("texture/tint")?]);
    }
    assert_eq!(fs::read(cooked)?, original);
    Ok(())
}

fn scan(root: &Path) -> Result<Index> {
    index::scan(
        root,
        &Index::default(),
        &Changes::default(),
        &JobProgress::default(),
    )
}

fn write_asset(root: &Path, id: &str, primary: &str, input: Option<&str>) -> Result<PathBuf> {
    let id = AssetId::parse(id)?;
    let mut dependencies = vec![Dependency {
        id: source::path_id(Path::new(primary))?,
        kind: DependencyKind::Source,
        hash: content_hash(b"prior"),
    }];
    if let Some(input) = input {
        dependencies.push(Dependency {
            id: source::input_path_id(Path::new(input))?,
            kind: DependencyKind::Source,
            hash: content_hash(b"prior"),
        });
    }
    let path = root.join("assets").join(id.relative_path());
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(
        &path,
        encode(&id, AssetKind::Texture, 1, &dependencies, b"prior")?,
    )?;
    Ok(path)
}

#[test]
fn source_reimport_batch_groups_changed_sources_once_by_asset() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    fs::create_dir(root.join("source"))?;
    fs::write(root.join("source/panel.png"), b"edited")?;
    fs::write(root.join("source/shared.png"), b"edited")?;
    fs::write(root.join("source/current.png"), b"prior")?;
    write_asset(
        root,
        "texture/zeta",
        "source/panel.png",
        Some("source/shared.png"),
    )?;
    write_asset(
        root,
        "texture/alpha",
        "source/current.png",
        Some("source/shared.png"),
    )?;
    write_asset(root, "texture/current", "source/current.png", None)?;

    let plan = plan_changed(&scan(root)?);
    assert_eq!(plan.source_count, 2);
    assert_eq!(plan.assets.len(), 2);
    assert_eq!(plan.assets[0].id.as_str(), "texture/alpha");
    assert_eq!(plan.assets[0].sources, [PathBuf::from("source/shared.png")]);
    assert_eq!(plan.assets[1].id.as_str(), "texture/zeta");
    assert_eq!(
        plan.assets[1].sources,
        [
            PathBuf::from("source/panel.png"),
            PathBuf::from("source/shared.png")
        ]
    );
    Ok(())
}

#[test]
fn source_reimport_batch_rejects_a_changed_fingerprint_or_candidate_after_review() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    fs::create_dir(root.join("source"))?;
    fs::write(root.join("source/one.png"), b"first edit")?;
    fs::write(root.join("source/two.png"), b"prior")?;
    let one = write_asset(root, "texture/one", "source/one.png", None)?;
    let two = write_asset(root, "texture/two", "source/two.png", None)?;
    let original = [fs::read(&one)?, fs::read(&two)?];
    let index = scan(root)?;
    let plan = plan_changed(&index);
    let progress = JobProgress::default();
    let assert_stale = || {
        let error = stage_changed(root, &index, plan.clone(), None, &progress)
            .err()
            .expect("review must be stale");
        assert!(error.to_string().contains("since review"), "{error:#}");
    };
    fs::write(root.join("source/one.png"), b"later edit")?;
    assert_stale();
    fs::write(root.join("source/one.png"), b"first edit")?;
    fs::write(root.join("source/two.png"), b"new candidate")?;
    assert_stale();
    assert_eq!([fs::read(&one)?, fs::read(&two)?], original);
    Ok(())
}

#[test]
fn source_reimport_batch_refuses_an_unresolved_legacy_sidecar_consumer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    fs::create_dir_all(root.join("source/models/textures"))?;
    fs::write(root.join("source/models/legacy.gltf"), b"invalid glTF")?;
    fs::write(root.join("source/models/textures/shared.png"), b"updated")?;
    write_asset(
        root,
        "texture/shared",
        "source/models/textures/shared.png",
        None,
    )?;
    let id = AssetId::parse("mesh/legacy")?;
    let legacy_path = id.relative_path();
    let cooked = root.join("assets").join(legacy_path);
    fs::create_dir_all(cooked.parent().unwrap())?;
    let legacy = source::legacy_id(&id, true);
    let dependencies = [
        Dependency {
            id: source::path_id(Path::new("source/models/legacy.gltf"))?,
            kind: DependencyKind::Source,
            hash: content_hash(b"prior document"),
        },
        Dependency {
            id: AssetId::parse(legacy.replace("/document", "/image-0"))?,
            kind: DependencyKind::Source,
            hash: content_hash(b"prior"),
        },
    ];
    fs::write(
        &cooked,
        encode(&id, AssetKind::Mesh, 1, &dependencies, b"prior")?,
    )?;
    let index = scan(root)?;
    let plan = plan_changed(&index);
    assert_eq!(plan.assets.len(), 1);
    let error = stage_changed(root, &index, plan, None, &JobProgress::default())
        .err()
        .expect("ambiguity in a legacy consumer must stop the batch");
    assert!(
        error
            .to_string()
            .contains("Reimport its glTF document first"),
        "{error:#}"
    );
    assert_eq!(fs::read_dir(root)?.count(), 2);
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn source_reimport_batch_preserves_live_assets_on_cook_or_install_failure() -> Result<()> {
    let Some(cooker) = std::env::var_os("ZEPH_TEST_COOKER").map(PathBuf::from) else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let root = root.path();
    fs::create_dir(root.join("source"))?;
    fs::write(root.join("source/first.png"), PNG)?;
    fs::write(root.join("source/second.png"), b"invalid PNG")?;
    let first = write_asset(root, "texture/first", "source/first.png", None)?;
    let second = write_asset(root, "texture/second", "source/second.png", None)?;
    let original = [fs::read(&first)?, fs::read(&second)?];
    let progress = JobProgress::default();
    let stage = || -> Result<_> {
        let index = scan(root)?;
        stage_changed(
            root,
            &index,
            plan_changed(&index),
            Some(cooker.clone()),
            &progress,
        )
    };
    let error = stage().err().expect("second cook must fail");
    let diagnostic = format!("{error:#}");
    assert!(
        diagnostic.contains("recook texture/second") && diagnostic.contains("Cooker failed"),
        "{diagnostic}"
    );
    assert_eq!([fs::read(&first)?, fs::read(&second)?], original);
    assert_eq!(fs::read_dir(root)?.count(), 2);

    fs::write(root.join("source/second.png"), PNG)?;
    let staged = stage()?;
    fs::write(root.join("source/first.png"), b"edited after cooking")?;
    let error = staged
        .install()
        .err()
        .expect("source changed after cooking");
    assert!(
        error.to_string().contains("changed during reimport"),
        "{error:#}"
    );
    assert_eq!([fs::read(&first)?, fs::read(&second)?], original);
    assert_eq!(fs::read_dir(root)?.count(), 2);

    fs::write(root.join("source/first.png"), PNG)?;
    let report = stage()?.install()?;
    assert!(report.source.is_none());
    assert_eq!(
        report.sources,
        [
            PathBuf::from("source/first.png"),
            PathBuf::from("source/second.png")
        ]
    );
    assert_eq!(
        report.assets,
        [
            AssetId::parse("texture/first")?,
            AssetId::parse("texture/second")?
        ]
    );
    for (path, old) in [first, second].into_iter().zip(original) {
        let bytes = fs::read(path)?;
        assert_ne!(bytes, old);
        assert_eq!(
            Asset::decode(&bytes)?.dependencies[0].hash,
            content_hash(PNG)
        );
    }
    Ok(())
}
