use super::*;
use zeph_asset::RUNTIME_LOCATIONS_FILE;

const RELOCATED_PROJECT: &str = r#"{
    "version": 1,
    "title": "Relocated runtime assets",
    "default_scene": "ui",
    "scenes": [
        {"id":"ui","title":"UI","background":[0,0,0],
         "geometry":{"type":"input_workshop"},
         "runtime_ui":{"document":"ui/workshop","font":"texture/canvas-font"}},
        {"id":"audio","title":"Audio","background":[0,0,0],
         "geometry":{"type":"spatial_audio","asset":"audio/loop","center":[0,0,-1],"travel":1,"period_seconds":4,"gain":1}},
        {"id":"script","title":"Script","background":[0,0,0],
         "geometry":{"type":"scripted_motion","script":"script/formation"}},
        {"id":"plugin","title":"Plugin","background":[0,0,0],
         "geometry":{"type":"plugin_motion","plugin":"plugin/shuttle"}}
    ]
}"#;

#[test]
fn malformed_location_registries_cannot_bind_assets() -> Result<()> {
    let fixture = Fixture::new()?;
    let assets = fixture.project.join(ASSETS);
    fs::create_dir(&assets)?;
    let metadata = assets.join(RUNTIME_LOCATIONS_FILE);
    let location = r#"{"id":"audio/loop","path":"moved/loop.wav"}"#;
    let mut cases = vec![
        (
            r#"{"id":"audio/loop","path":"loop.wav"}"#,
            "duplicate runtime asset ID",
        ),
        (
            r#"{"id":"audio/other","path":"moved/loop.wav"}"#,
            "duplicate runtime asset path",
        ),
        (
            r#"{"id":"audio/other","path":"moved/../loop.wav"}"#,
            "invalid runtime asset path",
        ),
        (
            r#"{"id":"audio/other","path":"moved/loop.luau"}"#,
            "needs a .wav file",
        ),
    ];
    if cfg!(windows) {
        cases.push((
            r#"{"id":"audio/other","path":"MOVED/LOOP.WAV"}"#,
            "duplicate runtime asset path",
        ));
    }
    for (other, expected) in cases {
        fs::write(
            &metadata,
            format!(r#"{{"version":1,"locations":[{location},{other}]}}"#),
        )?;
        let error = RuntimeAssetDir::open(&assets).err().unwrap();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
    Ok(())
}

#[test]
fn explicit_owner_takes_precedence_until_the_asset_returns_to_its_canonical_path() -> Result<()> {
    let fixture = Fixture::new()?;
    let assets = fixture.project.join(ASSETS);
    let original = AssetId::parse("audio/loop")?;
    let other = AssetId::parse("audio/other")?;
    fs::create_dir_all(assets.join("audio"))?;
    fs::write(assets.join("audio/other.wav"), WAVE)?;
    let mut registry = RuntimeAssetDir::open(&assets)?;
    registry.set_path(&original, "audio/other.wav")?;
    assert!(registry.set_path(&other, "audio/other.wav").is_err());
    if cfg!(windows) {
        assert_eq!(registry.registered_id("AUDIO/OTHER.WAV"), Some(&original));
        assert!(registry.set_path(&other, "AUDIO/OTHER.WAV").is_err());
    }
    fs::write(assets.join(RUNTIME_LOCATIONS_FILE), registry.encode()?)?;
    let mut registry = RuntimeAssetDir::open(&assets)?;
    assert!(registry.require(&other).is_err());
    let active = registry.require(&original)?;
    assert_eq!(active, assets.join("audio/other.wav").canonicalize()?);

    fs::rename(active, assets.join("audio/loop.wav"))?;
    assert!(registry.require(&original).is_err());
    registry.set_path(&original, "audio/loop.wav")?;
    fs::write(assets.join(RUNTIME_LOCATIONS_FILE), registry.encode()?)?;
    let registry = RuntimeAssetDir::open(&assets)?;
    assert_eq!(registry.registered_id("audio/other.wav"), None);
    assert_eq!(registry.registered_id("audio/loop.wav"), None);
    assert_eq!(
        registry.require(&original)?,
        assets.join("audio/loop.wav").canonicalize()?
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_metadata_links_and_aliases_through_directory_links() -> Result<()> {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new()?;
    let assets = fixture.project.join(ASSETS);
    fs::create_dir(&assets)?;
    let outside = tempfile::tempdir()?;
    let metadata = assets.join(RUNTIME_LOCATIONS_FILE);
    let outside_metadata = outside.path().join(RUNTIME_LOCATIONS_FILE);
    fs::write(&outside_metadata, br#"{"version":1,"locations":[]}"#)?;
    symlink(outside_metadata, &metadata)?;
    assert!(RuntimeAssetDir::open(&assets).is_err());
    fs::remove_file(&metadata)?;

    let id = AssetId::parse("audio/loop")?;
    let mut registry = RuntimeAssetDir::open(&assets)?;
    registry.set_path(&id, "moved/loop.wav")?;
    fs::write(&metadata, registry.encode()?)?;
    fs::write(outside.path().join("loop.wav"), WAVE)?;
    symlink(outside.path(), assets.join("moved"))?;
    assert!(registry.require(&id).is_err());
    assert!(RuntimeAssetDir::open(&assets)?.require(&id).is_err());
    Ok(())
}

#[test]
fn package_restores_canonical_paths_for_all_relocated_runtime_assets() -> Result<()> {
    let fixture = Fixture::new()?;
    let manifest = RELOCATED_PROJECT.as_bytes();
    fs::write(fixture.project.join(MANIFEST), manifest)?;
    fixture.write_asset("texture/canvas-font", super::runtime_ui::FONT)?;
    let assets = fixture.project.join(ASSETS);
    let mut registry = RuntimeAssetDir::open(&assets)?;
    fs::create_dir(assets.join("Relocated Assets"))?;
    let entries = [
        ("audio/loop", "Relocated Assets/Ambience.wav", WAVE),
        (
            "script/formation",
            "Relocated Assets/Formation.luau",
            SCRIPT,
        ),
        ("plugin/shuttle", "Relocated Assets/Shuttle.wasm", PLUGIN),
        (
            "ui/workshop",
            "Relocated Assets/Écran.json",
            super::runtime_ui::DOCUMENT,
        ),
    ];
    for (id, path, bytes) in entries {
        let id = AssetId::parse(id)?;
        fs::write(assets.join(path), bytes)?;
        registry.set_path(&id, path)?;
        let canonical = assets.join(runtime_relative_path(&id)?);
        fs::create_dir_all(canonical.parent().unwrap())?;
        fs::write(canonical, b"wrong bytes")?;
    }
    fs::write(assets.join(RUNTIME_LOCATIONS_FILE), registry.encode()?)?;
    let original = Project::load(&fixture.project)?;
    let audio = AssetId::parse("audio/loop")?;
    assert_eq!(
        original.audio_path(&audio),
        Some(assets.join(entries[0].1).canonicalize()?.as_path())
    );
    assert!(
        original
            .runtime_ui(&AssetId::parse("ui/workshop")?)
            .is_some()
    );

    fixture.pack()?;
    let packaged = fixture.output.join(ASSETS);
    for (id, path, bytes) in entries {
        assert_eq!(
            fs::read(packaged.join(runtime_relative_path(&AssetId::parse(id)?)?))?,
            bytes
        );
        assert!(!packaged.join(path).exists());
    }
    assert!(!packaged.join(RUNTIME_LOCATIONS_FILE).exists());
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, manifest);
    Project::load(&fixture.output)?;
    Ok(())
}
