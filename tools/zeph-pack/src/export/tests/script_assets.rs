use super::*;

use zeph_asset::RUNTIME_LOCATIONS_FILE;

#[test]
fn script_prefab_reference_exports_unplaced_nested_prefab_with_cooked_dependencies() -> Result<()> {
    let fixture = Fixture::new()?;
    let manifest = r#"{
        "version":1,"title":"Script prefab","default_scene":"lab",
        "prefabs":{
            "pickup":{"version":1,"entities":[{"id":"mounted","name":"Mounted"}],
                "instances":[{"anchor":"mounted","prefab":"model"}]},
            "model":{"version":1,"entities":[{"id":"shape","name":"Shape",
                "visual":{"type":"mesh","asset":"mesh/pickup-model"}}]}
        },
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"beacon","name":"Beacon","components":[
                {"type":"zeph/luau-script","version":1,"required":false,"fields":{
                    "source":"script/spawner",
                    "script_property/script/spawner/pickup":{"type":"prefab","value":"pickup"}
                }}
            ]}]
        }}]}"#;
    let path = fixture.project.join(MANIFEST);
    fs::write(
        &path,
        manifest.replace(r#""value":"pickup""#, r#""value":"unknown""#),
    )?;
    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("references unknown prefab \"unknown\""));
    fixture.assert_absent()?;

    fs::write(&path, manifest)?;
    let script_path = fixture.project.join("assets/script/spawner.luau");
    fs::create_dir_all(script_path.parent().unwrap())?;
    let script = b"--@property {\"name\":\"pickup\",\"type\":\"prefab\",\"default\":null}\nreturn function() return {} end\n";
    fs::write(&script_path, script)?;
    let error = fixture.pack().unwrap_err();
    assert!(
        format!("{error:#}").contains("cooked asset mesh/pickup-model is missing"),
        "{error:#}"
    );
    fixture.assert_absent()?;

    let dependent = mesh("mesh/runtime-only-dependency", &[], 1.0)?;
    fixture.write_asset("mesh/runtime-only-dependency", &dependent)?;
    let pickup = mesh(
        "mesh/pickup-model",
        &[dependency(&dependent, DependencyKind::Asset)?],
        1.0,
    )?;
    fixture.write_asset("mesh/pickup-model", &pickup)?;
    fixture.pack()?;
    let relocated = fixture.root.path().join("relocated game");
    fs::rename(&fixture.output, &relocated)?;
    fs::rename(&fixture.project, fixture.root.path().join("parked source"))?;
    let saved = Project::load(&relocated)?;
    assert_eq!(saved.prefabs()["pickup"].instances[0].prefab, "model");
    assert!(
        saved.scenes[0]
            .entities()
            .unwrap()
            .prefab_instances
            .is_empty()
    );
    assert_eq!(
        fs::read(relocated.join("assets/script/spawner.luau"))?,
        script
    );
    assert_eq!(
        names(&relocated.join("assets/mesh"))?,
        ["pickup-model.zasset", "runtime-only-dependency.zasset"]
    );
    assert!(!fixture.project.exists());
    Ok(())
}

const MANIFEST_WITH_REFERENCES: &[u8] = br#"{
    "version":1,"title":"Script references","default_scene":"lab",
    "prefabs":{"template":{
        "version":1,"entities":[{"id":"root","name":"Root","components":[
            {"type":"zeph/wasm-script","version":1,"fields":{
                "enabled":false,
                "script_property/plugin/old/model":{"type":"asset","value":"mesh/template"}
            }}
        ]}]}},
    "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
        "type":"entities","entities":[
            {"id":"beacon","name":"Beacon","visual":{"type":"cube"},"components":[
                {"type":"zeph/luau-script","version":1,"fields":{
                    "script_property/script/old/sound":{"type":"asset","value":"audio/script-chime"}
                }}
            ]},
            {"id":"linked","name":"Linked"}],
        "prefab_instances":[{"anchor":"linked","prefab":"template","overrides":{
            "root":{"components":{"zeph/wasm-script":{
                "type":"zeph/wasm-script","version":1,"fields":{
                    "script_property/plugin/old/model":{"type":"asset","value":"mesh/override"}
                }
            }}}
        }}]
    }}]}"#;

#[test]
fn script_asset_export_includes_relocated_references_and_cooked_dependencies() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), MANIFEST_WITH_REFERENCES)?;
    let assets = fixture.project.join(ASSETS);
    let moved = assets.join("collection");
    fs::create_dir_all(&moved)?;
    let shared = mesh("mesh/shared", &[], 1.0)?;
    let override_mesh = mesh(
        "mesh/override",
        &[dependency(&shared, DependencyKind::Asset)?],
        1.0,
    )?;
    fixture.write_asset("mesh/template", &mesh("mesh/template", &[], 1.0)?)?;
    fixture.write_asset("mesh/shared", &shared)?;
    fixture.write_asset("mesh/unused", &mesh("mesh/unused", &[], 1.0)?)?;
    fs::write(moved.join("Relocated model.zasset"), &override_mesh)?;
    fs::write(moved.join("sound.wav"), WAVE)?;
    let mut catalog = RuntimeAssetDir::open(&assets)?;
    catalog.set_path(
        &AssetId::parse("audio/script-chime")?,
        "collection/sound.wav",
    )?;
    fs::write(assets.join(RUNTIME_LOCATIONS_FILE), catalog.encode()?)?;

    let project = Project::load(&fixture.project)?;
    project.verify_script_property_assets()?;
    assert!(project.asset_ids().any(|id| id.as_str() == "mesh/override"));
    assert!(
        project
            .asset_ids()
            .any(|id| id.as_str() == "audio/script-chime")
    );
    fixture.pack()?;
    assert_eq!(
        names(&fixture.output.join("assets/mesh"))?,
        ["override.zasset", "shared.zasset", "template.zasset"]
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/override.zasset"))?,
        override_mesh
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/shared.zasset"))?,
        shared
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/audio/script-chime.wav"))?,
        WAVE
    );
    assert!(!fixture.output.join("assets/collection").exists());
    assert_eq!(
        fs::read(fixture.output.join(MANIFEST))?,
        MANIFEST_WITH_REFERENCES
    );
    Project::load(&fixture.output)?.verify_script_property_assets()?;
    Ok(())
}

#[test]
fn script_asset_export_rejects_missing_or_wrong_kind_without_publishing() -> Result<()> {
    let fixture = Fixture::new()?;
    let manifest = br#"{
        "version":1,"title":"Script references","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"beacon","name":"Beacon","components":[
                {"type":"zeph/luau-script","version":1,"fields":{
                    "script_property/script/old/model":{"type":"asset","value":"mesh/model"}
                }}]}]
        }}]}"#;
    fs::write(fixture.project.join(MANIFEST), manifest)?;
    let project = Project::load(&fixture.project)?;
    let missing = project.verify_script_property_assets().unwrap_err();
    assert!(format!("{missing:#}").contains("cooked asset mesh/model is missing"));
    let missing = fixture.pack().unwrap_err();
    assert!(format!("{missing:#}").contains("cooked asset mesh/model is missing"));
    fixture.assert_absent()?;

    let source = Asset::decode(include_bytes!(
        "../../../../../projects/showcase/assets/texture/checker.zasset"
    ))?;
    let wrong = encode(
        &AssetId::parse("mesh/model")?,
        source.kind,
        source.schema_version,
        &source.dependencies,
        source.payload,
    )?;
    fixture.write_asset("mesh/model", &wrong)?;
    let wrong_kind = fixture.pack().unwrap_err();
    assert!(
        format!("{wrong_kind:#}")
            .contains("script property asset mesh/model is Texture; expected Mesh")
    );
    fixture.assert_absent()?;
    Ok(())
}
