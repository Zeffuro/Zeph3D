use std::{fs, time::Duration};

use anyhow::{Context, Result};
use zeph_rhi::Extent;

use crate::{Project, SceneRenderer};

const MANIFEST: &str = r#"{
    "version":1,"title":"Ray query test","default_scene":"lab",
    "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
        "type":"entities","entities":[
            {"id":"probe","name":"Probe","components":[
                {"type":"zeph/wasm-script","version":1,"fields":{"source":"plugin/ray-guest"}}]},
            {"id":"group","name":"Group","transform":{"translation":[2,0,0]}},
            {"id":"target","name":"Target","parent":"group","transform":{"translation":[-2,0,0]},
             "visual":{"type":"cube"},"components":[
                {"type":"zeph/box-collider-3d","version":1},
                {"type":"zeph/outline","version":1,"fields":{
                    "enabled":false,"red":0.875,"green":0.25,"blue":0.5}}]}
        ]
    }}]}"#;

#[test]
fn entity_wasm_ray_queries_commit_outline_and_rollback_on_trap() -> Result<()> {
    let root = tempfile::tempdir()?;
    let plugin_dir = root.path().join("assets/plugin");
    fs::create_dir_all(&plugin_dir)?;
    fs::write(
        plugin_dir.join("ray-guest.wasm"),
        include_bytes!("ray_guest.wasm"),
    )?;
    fs::write(root.path().join("project.json"), MANIFEST)?;
    let project = Project::load(root.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let extent = Extent {
        width: 640,
        height: 480,
    };
    let outlined = |scene: &mut SceneRenderer, elapsed| -> Result<bool> {
        let frame = scene.frame_at_current_pose(&project, extent, elapsed)?;
        Ok(frame
            .vertices
            .iter()
            .any(|vertex| vertex.color == [0.875, 0.25, 0.5, 1.0]))
    };
    assert!(!outlined(&mut scene, Duration::ZERO)?);
    assert!(outlined(&mut scene, Duration::from_millis(17))?);
    assert!(scene.entity_wasm_fault("probe").is_none());

    assert!(outlined(&mut scene, Duration::from_millis(34))?);
    let fault = scene
        .entity_wasm_fault("probe")
        .context("expected the deliberate trap after the second Outline write")?;
    assert!(
        fault.contains("Wasm actor index is out of range"),
        "{fault}"
    );
    Ok(())
}
