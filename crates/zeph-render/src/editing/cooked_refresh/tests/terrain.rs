use crate::{TerrainLayer, TerrainSettings};

use super::*;

fn terrain() -> TerrainSettings {
    let mut terrain = TerrainSettings::default();
    let mut layer = TerrainLayer::new("Dirt".into(), [1.0; 3], 0.8, terrain.heights.len());
    layer.weights[0] = 0.5;
    terrain.layers.push(layer);
    terrain
}

fn terrain_scene(terrain: &TerrainSettings) -> Value {
    scene(
        "hill",
        json!({"type":"entities", "entities":[], "terrain": terrain}),
    )
}

fn set_terrain(terrain: &TerrainSettings) -> EditCommand {
    EditCommand::SetTerrain {
        scene: "hill".into(),
        terrain: Some(terrain.clone()),
    }
}

#[test]
fn terrain_texture_assignment_validates_and_publishes_only_on_success() -> Result<()> {
    let fixture = Fixture::new()?;
    let linear = "texture/linear";
    fixture.copy("texture/swatch-normal", linear)?;
    let terrain = terrain();
    let mut session = fixture.session(vec![terrain_scene(&terrain)], json!({}))?;
    let original = session.manifest_json()?;
    let revision = session.revision();
    let valid_id = AssetId::parse(TEXTURE)?;
    assert!(!session.project.textures.contains_key(&valid_id));

    let mut assigned = terrain.clone();
    assigned.layers[0].base_color_texture = Some(valid_id.clone());
    for (candidate, diagnostic) in [
        (
            "texture/missing",
            "terrain base color texture texture/missing",
        ),
        (linear, "must be sRGB"),
    ] {
        let mut invalid = assigned.clone();
        let mut layer = invalid.layers[0].clone();
        layer.weights.fill(0.0);
        layer.base_color_texture = Some(AssetId::parse(candidate)?);
        invalid.layers.push(layer);
        let result = session.execute(set_terrain(&invalid));
        assert!(format!("{:#}", result.unwrap_err()).contains(diagnostic));
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, original);
        assert!(!session.project.textures.contains_key(&valid_id));
    }

    assigned.layers[0].tile_size = [1.5, 3.0];
    session.execute(set_terrain(&assigned))?;
    let saved = session.manifest_json()?;
    assert_eq!(
        session.project.cooked_asset_ids().collect::<Vec<_>>(),
        [&valid_id]
    );
    assert_eq!(session.inspect_scene("hill")?.assets, [&valid_id]);
    assert!(session.project.textures[&valid_id].srgb());

    let path = fixture.0.path().join(PROJECT_MANIFEST);
    fs::write(&path, &saved)?;
    let reopened = EditSession::load_manifest(&path)?;
    assert_eq!(reopened.manifest_json()?, saved);
    assert!(reopened.project.textures[&valid_id].srgb());

    session.execute(set_terrain(&terrain))?;
    assert_eq!(session.manifest_json()?, original);
    assert!(session.project.cooked_asset_ids().next().is_none());
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}

#[test]
fn terrain_texture_preview_cannot_author_a_missing_cooked_file() -> Result<()> {
    let fixture = Fixture::new()?;
    let terrain = terrain();
    let mut session = fixture.session(vec![terrain_scene(&terrain)], json!({}))?;
    let before = session.manifest_json()?;
    let id = AssetId::parse(TEXTURE)?;
    let mut assigned = terrain.clone();
    assigned.layers[0].base_color_texture = Some(id.clone());
    let mut invalid = terrain;
    invalid.layers[0].base_color_texture = Some(AssetId::parse("texture/missing")?);

    session.begin_transaction()?;
    assert!(
        session
            .preview_transaction([set_terrain(&assigned), set_terrain(&invalid)])
            .is_err()
    );
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());

    session.begin_transaction()?;
    session.preview_transaction([set_terrain(&assigned)])?;
    session.cancel_transaction()?;
    fs::remove_file(fixture.assets().join(id.relative_path()))?;
    let error = session.execute(set_terrain(&assigned)).unwrap_err();
    assert!(format!("{error:#}").contains(&format!("terrain base color texture {id}")));
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn terrain_texture_refresh_validates_live_bindings_and_both_history_directions() -> Result<()> {
    let fixture = Fixture::new()?;
    let terrain = terrain();
    let mut session = fixture.session(vec![terrain_scene(&terrain)], json!({}))?;
    let id = AssetId::parse(TEXTURE)?;
    let mut assigned = terrain.clone();
    assigned.layers[0].base_color_texture = Some(id.clone());
    session.execute(set_terrain(&assigned))?;
    let original = session.project.textures[&id].clone();

    fixture.copy("texture/swatch-base-color", TEXTURE)?;
    assert!(session.apply_cooked_refresh(fixture.load(&[TEXTURE])?)?);
    let accepted = session.project.textures[&id].clone();
    assert_ne!(original, accepted);

    fixture.copy("texture/swatch-normal", TEXTURE)?;
    let expect_failure = |session: &mut EditSession, history: Option<&str>| -> Result<()> {
        let manifest = session.manifest_json()?;
        let revision = session.revision();
        let result = session.apply_cooked_refresh(fixture.load(&[TEXTURE])?);
        let diagnostic = format!("{:#}", result.unwrap_err());
        assert!(diagnostic.contains("must be sRGB"));
        if let Some(history) = history {
            assert!(diagnostic.contains(history), "{diagnostic}");
        }
        assert_eq!(session.manifest_json()?, manifest);
        assert_eq!(session.revision(), revision);
        assert_eq!(session.project.textures[&id], accepted);
        Ok(())
    };
    expect_failure(&mut session, None)?;
    session.execute(set_terrain(&terrain))?;
    expect_failure(&mut session, Some("undo entry"))?;
    session.execute(EditCommand::Undo {})?;
    session.execute(EditCommand::Undo {})?;
    expect_failure(&mut session, Some("redo entry"))?;
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.project.cooked_asset_ids().next(), Some(&id));

    let Err(error) = fixture.session(vec![terrain_scene(&assigned)], json!({})) else {
        panic!("linear terrain texture must fail load");
    };
    assert!(format!("{error:#}").contains("must be sRGB"));
    Ok(())
}

#[test]
fn staged_terrain_texture_validation_keeps_the_live_cache_and_edit_history() -> Result<()> {
    let live = Fixture::new()?;
    let staged = Fixture::new()?;
    let terrain = terrain();
    let id = AssetId::parse(TEXTURE)?;
    let mut assigned = terrain.clone();
    assigned.layers[0].base_color_texture = Some(id.clone());
    let mut session = live.session(vec![terrain_scene(&terrain)], json!({}))?;
    let path = live.assets().join(id.relative_path());
    let bytes = fs::read(&path)?;
    staged.copy("texture/swatch-normal", TEXTURE)?;
    let read_candidate = || -> Result<_> {
        let directory = CookedAssetDir::open(&staged.assets())?;
        Ok(BTreeMap::from([(id.clone(), directory.load_texture(&id)?)]))
    };
    let linear = read_candidate()?;
    let expect_failure = |session: &mut EditSession, context: &str| -> Result<()> {
        let scene = serde_json::to_value(session.inspect_scene("hill")?)?;
        let state = (
            session.revision(),
            session.is_dirty(),
            session.can_undo(),
            session.can_redo(),
            session.has_active_transaction(),
        );
        let resident = session.project.textures[&id].clone();
        let error = session
            .validate_staged_terrain_textures(&linear)
            .unwrap_err();
        let diagnostic = format!("{error:#}");
        assert!(
            diagnostic.contains(context) && diagnostic.contains("must be sRGB"),
            "{diagnostic}"
        );
        assert_eq!(serde_json::to_value(session.inspect_scene("hill")?)?, scene);
        assert_eq!(
            state,
            (
                session.revision(),
                session.is_dirty(),
                session.can_undo(),
                session.can_redo(),
                session.has_active_transaction(),
            )
        );
        assert_eq!(session.project.textures[&id], resident);
        assert_eq!(fs::read(&path)?, bytes);
        Ok(())
    };

    session.execute(set_terrain(&assigned))?;
    expect_failure(&mut session, "terrain base color")?;
    session.begin_transaction()?;
    session.preview_transaction([set_terrain(&terrain)])?;
    expect_failure(&mut session, "before active edit")?;
    session.cancel_transaction()?;
    session.execute(set_terrain(&terrain))?;
    expect_failure(&mut session, "undo entry")?;
    session.execute(EditCommand::Undo {})?;
    session.execute(EditCommand::Undo {})?;
    expect_failure(&mut session, "redo entry")?;
    session.execute(EditCommand::Redo {})?;

    staged.copy("texture/swatch-base-color", TEXTURE)?;
    let srgb = read_candidate()?;
    assert_ne!(srgb[&id], session.project.textures[&id]);
    session.validate_staged_terrain_textures(&srgb)?;
    assert_eq!(fs::read(&path)?, bytes);
    assert!(session.can_undo() && session.can_redo());
    Ok(())
}
