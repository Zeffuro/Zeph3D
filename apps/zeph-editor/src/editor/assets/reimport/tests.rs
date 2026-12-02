use std::fs;

use serde_json::json;
use zeph_asset::{content_hash, encode};

use super::{
    super::{AssetBrowser, Outcome},
    *,
};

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
