use std::fs;

use serde_json::json;
use zeph_asset::{Dependency, content_hash, encode};

use super::{
    super::{AssetBrowser, Outcome},
    *,
};

#[test]
fn current_source_recook_is_explicit_and_skips_missing_source_dependencies() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    let source_path = Path::new("source/panel.png");
    let source_bytes =
        include_bytes!("../../../../../../projects/showcase/source/swatch-base-color.png");
    fs::create_dir(root.join("source"))?;
    fs::write(root.join(source_path), source_bytes)?;
    let texture = Asset::decode(include_bytes!(
        "../../../../../../projects/showcase/assets/texture/checker.zasset"
    ))?;
    let dependency = Dependency {
        id: source::path_id(source_path)?,
        hash: content_hash(source_bytes),
        kind: DependencyKind::Source,
    };
    let missing = Dependency {
        id: source::input_path_id(Path::new("source/missing.png"))?,
        hash: content_hash(b"missing"),
        kind: DependencyKind::Source,
    };
    let write = |name: &str, dependencies: &[Dependency]| -> Result<_> {
        let id = AssetId::parse(name)?;
        let path = root.join("assets").join(id.relative_path());
        fs::create_dir_all(path.parent().unwrap())?;
        let bytes = encode(
            &id,
            texture.kind,
            texture.schema_version,
            dependencies,
            texture.payload,
        )?;
        fs::write(&path, &bytes)?;
        Ok((id, path, bytes))
    };
    let (id, path, previous) = write("texture/panel", std::slice::from_ref(&dependency))?;
    let (_, blocked_path, blocked) = write("texture/blocked", &[dependency, missing])?;
    let progress = JobProgress::default();
    let index = index::scan(root, &Index::default(), &Changes::default(), &progress)?;
    assert!(review_sources(&index).plan.is_empty());
    let actions = SourceReimportActions::new(&index, 0, index.find(source_path).unwrap());
    assert!(!actions.changed && actions.recook);

    let request = serde_json::from_value(json!({"source": source_path}))?;
    let error = stage(root, &index, request, &progress).err().unwrap();
    assert!(error.to_string().contains("No cooked assets need reimport"));
    assert_eq!(fs::read(&path)?, previous);

    let cooker = std::env::var_os("ZEPH_TEST_COOKER").map(PathBuf::from);
    let request = serde_json::from_value(json!({
        "source": source_path,
        "recook_current": true,
        "cooker": cooker.clone().unwrap_or_else(|| root.join("missing-cooker")),
    }))?;
    let staged = stage(root, &index, request, &progress);
    if cooker.is_some() {
        let staged = staged?;
        assert_eq!(fs::read(&path)?, previous);
        assert_eq!(staged.install()?.assets, [id]);
        assert_ne!(fs::read(path)?, previous);
    } else {
        let error = format!("{:#}", staged.err().unwrap());
        assert!(error.contains("recook texture/panel") && error.contains("missing-cooker"));
    }
    assert_eq!(fs::read(blocked_path)?, blocked);
    Ok(())
}

#[test]
fn staged_reimport_rejects_terrain_replacement_before_publication() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    let ground = AssetId::parse("texture/ground")?;
    let other = AssetId::parse("texture/other")?;
    let construct = |source: &str, id: &AssetId| -> Result<Vec<u8>> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase/assets/texture")
            .join(format!("{source}.zasset"));
        let bytes = fs::read(file)?;
        let asset = Asset::decode(&bytes)?;
        encode(id, asset.kind, asset.schema_version, &[], asset.payload)
    };
    let prior = construct("checker", &ground)?;
    let other_prior = construct("checker", &other)?;
    fs::create_dir_all(root.join("assets/texture"))?;
    let path = root.join("assets").join(ground.relative_path());
    let other_path = root.join("assets").join(other.relative_path());
    fs::write(&path, &prior)?;
    fs::write(&other_path, &other_prior)?;
    let manifest = root.join("project.json");
    let document = serde_json::to_vec(&json!({
        "version": 1, "title": "Terrain reimport", "default_scene": "ground",
        "scenes": [{"id": "ground", "title": "Ground", "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": [], "terrain": {
                "origin": [0, 0, 0], "width": 2, "depth": 2, "cell_size": 2,
                "heights": [0, 0, 0, 0], "low_color": [0, 0, 0], "high_color": [1, 1, 1],
                "layers": [{"name": "Ground", "color": [1, 1, 1], "roughness": 0.8,
                    "weights": [1, 1, 1, 1], "base_color_texture": ground}]
            }}
        }]
    }))?;
    fs::write(&manifest, &document)?;
    let mut session = EditSession::load_manifest(&manifest)?;
    let mut browser = AssetBrowser::with_index(&root, Index::default());
    let stage = |replacement: &str, batch: bool| -> Result<StagedReimport> {
        let targets = if batch {
            vec![&ground, &other]
        } else {
            vec![&ground]
        };
        let replacements = targets.iter().map(|id| id.relative_path()).collect();
        let tree = tree::StagedTree::build(&root, &replacements, &JobProgress::default())?;
        let mut textures = BTreeMap::new();
        let mut original = BTreeMap::new();
        for id in targets {
            let relative = id.relative_path();
            let live = root.join("assets").join(&relative);
            original.insert(live.clone(), content_hash(&fs::read(live)?));
            let name = if id == &ground {
                replacement
            } else {
                "swatch-base-color"
            };
            let bytes = construct(name, id)?;
            fs::write(tree.assets().join(relative), &bytes)?;
            textures.insert(id.clone(), Texture::decode(&Asset::decode(&bytes)?)?);
        }
        Ok(StagedReimport {
            texture_settings: None,
            root: root.clone(),
            tree,
            inputs: BTreeMap::new(),
            original,
            report: ReimportReport {
                source: (!batch).then(|| "source/ground.ktx2".into()),
                sources: if batch {
                    vec!["source/ground.ktx2".into(), "source/other.ktx2".into()]
                } else {
                    Vec::new()
                },
                assets: textures.keys().cloned().collect(),
                retained_backup: None,
            },
            textures,
        })
    };
    for batch in [false, true] {
        browser.publish_reimport(stage("swatch-normal", batch)?, Some(&mut session));
        assert!(
            matches!(&browser.outcome, Outcome::Failed(error) if error.contains("must be sRGB"))
        );
        assert!(browser.take_reimport_notice().is_none());
        assert!(!browser.is_busy());
        assert!(browser.reimport_notice.status.is_idle());
        assert_eq!(fs::read(&path)?, prior);
        assert_eq!(fs::read(&other_path)?, other_prior);
        assert_eq!(fs::read(&manifest)?, document);
        EditSession::load_manifest(&manifest)?;
    }

    browser.publish_reimport(stage("swatch-base-color", true)?, Some(&mut session));
    assert!(matches!(&browser.outcome, Outcome::Reimported(_)));
    assert_eq!(browser.take_reimport_notice().unwrap().1.len(), 2);
    assert_ne!(fs::read(path)?, prior);
    assert_ne!(fs::read(other_path)?, other_prior);
    assert_eq!(fs::read(&manifest)?, document);
    EditSession::load_manifest(&manifest)?;
    Ok(())
}
