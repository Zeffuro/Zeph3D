use super::*;

use zeph_asset::RUNTIME_LOCATIONS_FILE;

#[test]
fn entity_wasm_exports_direct_and_prefab_plugin_references() -> Result<()> {
    let fixture = Fixture::new()?;
    let manifest = br#"{
        "version":1,"title":"Rust script export","default_scene":"lab",
        "prefabs":{"idle":{
            "version":1,"entities":[{"id":"root","name":"Root","components":[
                {"type":"zeph/wasm-script","version":1,"required":false,"fields":{"source":"plugin/template","enabled":false}}
            ]}]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"beacon","name":"Beacon","visual":{"type":"cube"},"components":[
                    {"type":"zeph/wasm-script","version":1,"required":false,"fields":{"source":"plugin/direct"}}
                ]},
                {"id":"linked","name":"Linked"}],
            "prefab_instances":[{"anchor":"linked","prefab":"idle","overrides":{
                "root":{"components":{"zeph/wasm-script":{
                    "type":"zeph/wasm-script","version":1,"required":false,"fields":{"source":"plugin/override"}
                }}}
            }}]
        }}]}"#;
    fs::write(fixture.project.join(MANIFEST), manifest)?;
    let assets = fixture.project.join(ASSETS);
    let plugins = assets.join("plugin");
    let relocated = assets.join("relocated");
    fs::create_dir_all(&plugins)?;
    fs::create_dir(&relocated)?;
    fs::write(plugins.join("direct.wasm"), PLUGIN)?;
    fs::write(plugins.join("unused.wasm"), PLUGIN)?;
    fs::write(relocated.join("built.wasm"), PLUGIN)?;
    let mut registry = RuntimeAssetDir::open(&assets)?;
    registry.set_path(&AssetId::parse("plugin/override")?, "relocated/built.wasm")?;
    fs::write(assets.join(RUNTIME_LOCATIONS_FILE), registry.encode()?)?;

    let error = fixture.pack().unwrap_err();
    assert!(
        format!("{error:#}").contains("plugin/template"),
        "{error:#}"
    );
    fixture.assert_absent()?;
    fs::write(plugins.join("template.wasm"), PLUGIN)?;
    fixture.pack()?;
    assert_eq!(
        names(&fixture.output.join("assets/plugin"))?,
        ["direct.wasm", "override.wasm", "template.wasm"]
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/plugin/override.wasm"))?,
        PLUGIN
    );
    assert_eq!(
        Project::load(&fixture.output)?.plugin_asset_ids().count(),
        3
    );
    Ok(())
}
