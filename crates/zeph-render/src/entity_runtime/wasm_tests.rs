use anyhow::Result;

use crate::{Project, SceneRenderer};

#[cfg(feature = "wasm")]
mod ray;

const PROJECT: &str = r#"{
    "version":1,"title":"Rust script test","default_scene":"lab",
    "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
        "type":"entities","entities":[
            {"id":"active","name":"Active","visual":{"type":"cube"},
             "components":[{"type":"zeph/wasm-script","version":1,
                "fields":{"source":"plugin/shuttle"}}]},
            {"id":"disabled","name":"Disabled","visual":{"type":"cube"},
             "components":[{"type":"zeph/wasm-script","version":1,
                "fields":{"source":"plugin/shuttle","enabled":false}}]}]
    }}]}"#;

#[cfg(feature = "wasm")]
#[test]
fn entity_wasm_runs_only_in_play_and_reopens_the_artifact_at_restart() -> Result<()> {
    use std::{fs, time::Duration};

    let root = tempfile::tempdir()?;
    let artifact = root.path().join("assets/plugin/shuttle.wasm");
    fs::create_dir_all(artifact.parent().unwrap())?;
    fs::write(
        &artifact,
        include_bytes!("../../../../projects/showcase/assets/plugin/shuttle.wasm"),
    )?;
    fs::write(root.path().join("project.json"), PROJECT)?;
    let project = Project::load(root.path())?;
    let sample = |renderer: &mut SceneRenderer| -> Result<_> {
        renderer.advance_simulation(Duration::from_millis(17))?;
        assert!(renderer.entity_wasm_faults().next().is_none());
        let position = |id| {
            renderer
                .authored_translations()
                .find_map(|(name, position)| (name == id).then_some(position))
                .unwrap()
        };
        Ok([position("active"), position("disabled")])
    };
    assert_eq!(
        sample(&mut SceneRenderer::authored(&project, 0)?)?,
        [[0.0; 3]; 2]
    );
    assert_eq!(
        sample(&mut SceneRenderer::new(&project, 0)?)?,
        [[-1.8125, 0.375, -0.875], [0.0; 3]]
    );

    fs::write(&artifact, b"\0asm\x01\0\0\0")?;
    let error = SceneRenderer::new(&project, 0).err().unwrap();
    assert!(format!("{error:#}").contains("find Wasm plugin ABI version"));
    Ok(())
}

#[cfg(not(feature = "wasm"))]
#[test]
fn required_entity_rust_script_needs_wasm_for_play() -> Result<()> {
    let project = Project::read_manifest(PROJECT.as_bytes())?;
    SceneRenderer::authored(&project, 0)?;
    let error = SceneRenderer::new(&project, 0).err().unwrap();
    assert!(format!("{error:#}").contains("requires a Wasm-enabled build"));
    Ok(())
}

#[test]
fn entity_rust_and_luau_cannot_drive_the_same_translation() {
    let manifest = PROJECT.replace(
        r#""source":"plugin/shuttle"}}]"#,
        r#""source":"plugin/shuttle"}},
            {"type":"zeph/luau-script","version":1,"fields":{"source":"script/lift"}}]"#,
    );
    let error = Project::read_manifest(manifest.as_bytes()).unwrap_err();
    assert!(format!("{error:#}").contains("cannot use Rust Script and Luau Script together"));
}
