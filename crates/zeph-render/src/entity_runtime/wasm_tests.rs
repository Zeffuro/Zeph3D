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
fn wasm_candidate_rejects_invalid_modules_and_unused_assets_without_replacing_play() -> Result<()> {
    use std::{fs, time::Duration};
    use zeph_asset::{AssetId, MAX_WASM_PLUGIN_BYTES};

    let root = tempfile::tempdir()?;
    let path = root.path().join("assets/plugin/shuttle.wasm");
    fs::create_dir_all(path.parent().unwrap())?;
    let original = include_bytes!("../../../../projects/showcase/assets/plugin/shuttle.wasm");
    fs::write(&path, original)?;
    fs::write(path.with_file_name("off.wasm"), original)?;
    let manifest = PROJECT.replace(
        r#""source":"plugin/shuttle","enabled":false"#,
        r#""source":"plugin/off","enabled":false"#,
    );
    fs::write(root.path().join("project.json"), manifest)?;
    let project = Project::load(root.path())?;
    let mut running = SceneRenderer::new(&project, 0)?;
    running.advance_simulation(Duration::from_millis(17))?;
    let reject = |id: &str, bytes: &[u8], reason: &str| -> Result<()> {
        let error = SceneRenderer::with_wasm_candidate(&project, 0, &AssetId::parse(id)?, bytes)
            .err()
            .expect("candidate must be rejected");
        let details = format!("{error:#}");
        assert!(details.contains(reason), "{details}");
        Ok(())
    };
    reject("plugin/off", original, "not active")?;
    reject("plugin/unknown", original, "not active")?;
    reject("plugin/shuttle", b"broken", "invalid core Wasm header")?;
    let oversized = vec![0; MAX_WASM_PLUGIN_BYTES + 1];
    reject("plugin/shuttle", &oversized, "size limit")?;
    reject(
        "plugin/shuttle",
        b"\0asm\x01\0\0\0",
        "find Wasm plugin ABI version",
    )?;
    let mut bad_schema = super::pack_rust_script_properties(
        r#"//@property {"name":"count","type":"integer","default":1}"#,
        original,
    )?;
    *bad_schema.last_mut().unwrap() = b'!';
    let reason = super::rust_script_properties(&bad_schema).unwrap_err();
    reject("plugin/shuttle", &bad_schema, &reason.to_string())?;
    assert_eq!(fs::read(path)?, original.as_slice());
    running.advance_simulation(Duration::from_millis(34))?;
    assert_eq!(
        running.runtime_local_translation("active"),
        Some([-1.75, 0.375, -0.875])
    );
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn entity_wasm_runs_only_in_play_and_reopens_the_artifact_at_restart() -> Result<()> {
    use std::{fs, time::Duration};

    let root = tempfile::tempdir()?;
    let artifact = root.path().join("assets/plugin/shuttle.wasm");
    fs::create_dir_all(artifact.parent().unwrap())?;
    let original = include_bytes!("../../../../projects/showcase/assets/plugin/shuttle.wasm");
    fs::write(&artifact, original)?;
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
    let expected = [[-1.8125, 0.375, -0.875], [0.0; 3]];
    assert_eq!(sample(&mut SceneRenderer::new(&project, 0)?)?, expected);

    let mut changed = original.to_vec();
    let instruction = [0x43, 0, 0, 0xc0, 0x3e]; // f32.const 0.375 in shuttle.wat
    let offsets: Vec<_> = changed
        .windows(instruction.len())
        .enumerate()
        .filter_map(|(offset, bytes)| (bytes == instruction).then_some(offset))
        .collect();
    let &[offset] = offsets.as_slice() else {
        anyhow::bail!("expected one Shuttle height instruction");
    };
    changed[offset + 1..offset + instruction.len()].copy_from_slice(&0.5_f32.to_le_bytes());
    let asset = zeph_asset::AssetId::parse("plugin/shuttle")?;
    let mut candidate = SceneRenderer::with_wasm_candidate(&project, 0, &asset, &changed)?;
    assert_eq!(candidate.simulation_elapsed(), Duration::ZERO);
    assert_eq!(sample(&mut candidate)?, [[-1.8125, 0.5, -0.875], [0.0; 3]]);
    assert_eq!(fs::read(&artifact)?, original.as_slice());
    assert_eq!(sample(&mut SceneRenderer::new(&project, 0)?)?, expected);
    fs::write(&artifact, changed)?;
    assert_eq!(
        sample(&mut SceneRenderer::new(&project, 0)?)?,
        [[-1.8125, 0.5, -0.875], [0.0; 3]]
    );

    fs::write(&artifact, b"\0asm\x01\0\0\0")?;
    let error = SceneRenderer::new(&project, 0).err().unwrap();
    assert!(format!("{error:#}").contains("find Wasm plugin ABI version"));
    fs::remove_file(&artifact)?;
    let error = SceneRenderer::new(&project, 0).err().unwrap();
    assert!(format!("{error:#}").contains("plugin/shuttle"));
    fs::write(&artifact, original)?;
    assert_eq!(sample(&mut SceneRenderer::new(&project, 0)?)?, expected);
    Ok(())
}

#[cfg(all(feature = "luau", feature = "wasm"))]
#[test]
fn placed_and_spawned_wasm_shuttles_update_on_fixed_steps() -> Result<()> {
    use std::{fs, time::Duration};

    use glam::Vec3;
    use zeph_scene::Runtime;

    use super::{EntitySkins, MeshSurfaces, ViewStyle, attach_runtime_components, spawn};

    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    fs::create_dir_all(assets.join("plugin"))?;
    fs::create_dir_all(assets.join("script"))?;
    fs::write(
        assets.join("plugin/shuttle.wasm"),
        include_bytes!("../../../../projects/showcase/assets/plugin/shuttle.wasm"),
    )?;
    fs::write(
        assets.join("script/spawn.luau"),
        r#"--!strict
--@property {"name":"target","type":"prefab","default":null}
return function(tick)
    if tick == 1 then
        assert(world.spawn(script.target, {x=-4,y=0,z=0}))
        assert(world.spawn(script.target, {x=4,y=0,z=0}))
    end
    return {}
end
"#,
    )?;
    fs::write(
        root.path().join("project.json"),
        br#"{
          "version":1,"title":"Wasm shuttle copies","default_scene":"lab",
          "prefabs":{"shuttle":{"version":1,"entities":[
            {"id":"base","name":"Base"},
            {"id":"shuttle","name":"Shuttle","parent":"base","visual":{"type":"cube"},
             "transform":{"translation":[0,1,0]},
             "components":[{"type":"zeph/wasm-script","version":1,
                            "fields":{"source":"plugin/shuttle"}}]}
          ]}},
          "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
              {"id":"placed","name":"Placed shuttle","visual":{"type":"cube"},
               "components":[{"type":"zeph/wasm-script","version":1,
                              "fields":{"source":"plugin/shuttle"}}]},
              {"id":"spawner","name":"Spawner",
               "components":[{"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn",
                 "script_property/script/spawn/target":{"type":"prefab","value":"shuttle"}}}]}
            ]}}]
        }"#,
    )?;
    let project = Project::load(root.path())?;
    let definition = &project.scenes[0];
    let scene = definition.entities().unwrap();
    let mut runtime = Runtime::default();
    let mut surfaces = MeshSurfaces::default();
    let mut skins = EntitySkins::new(false);
    let ids = spawn(
        &mut runtime,
        &project,
        scene,
        &Default::default(),
        &mut surfaces,
        (ViewStyle::Standard, false),
        &mut skins,
    )?;
    attach_runtime_components(
        &mut runtime,
        &project,
        scene,
        &ids,
        definition,
        (&mut surfaces, &mut skins),
        &mut Default::default(),
    )?;
    let entity = |name| {
        ids.iter()
            .find_map(|(&entity, id)| (id == name).then_some(entity))
            .unwrap()
    };
    let placed = entity("placed");
    let position = |runtime: &Runtime, entity| runtime.fixed_rigid_transform(entity).unwrap().0;
    let spawned = |runtime: &Runtime| {
        let mut rows = Vec::new();
        runtime.visit_spawned_hierarchy(|node| {
            if node.name == "Shuttle" {
                rows.push((node.instance, node.entity, position(runtime, node.entity)));
            }
        });
        rows.sort_unstable_by_key(|row| row.0);
        rows
    };
    assert_eq!(runtime.advance_current_pose(Duration::ZERO)?.fixed_steps, 0);
    assert_eq!(position(&runtime, placed), Vec3::ZERO);
    assert!(spawned(&runtime).is_empty());

    let tick = Duration::from_nanos(16_666_667);
    assert_eq!(runtime.advance_current_pose(tick)?.fixed_steps, 1);
    assert_eq!(
        position(&runtime, placed),
        Vec3::new(-1.8125, 0.375, -0.875)
    );
    let copies = spawned(&runtime);
    assert_eq!(copies.len(), 2);
    assert_ne!(copies[0].1, copies[1].1);
    assert_eq!(copies[0].2, Vec3::new(-4.0, 1.0, 0.0));
    assert_eq!(copies[1].2, Vec3::new(4.0, 1.0, 0.0));

    for x in [-1.75, -1.6875] {
        assert_eq!(runtime.advance_current_pose(tick)?.fixed_steps, 1);
        let shuttle = Vec3::new(x, 0.375, -0.875);
        assert_eq!(position(&runtime, placed), shuttle);
        assert_eq!(
            spawned(&runtime),
            vec![
                (copies[0].0, copies[0].1, shuttle - 4.0 * Vec3::X),
                (copies[1].0, copies[1].1, shuttle + 4.0 * Vec3::X),
            ]
        );
    }
    assert_eq!(runtime.luau_fault(entity("spawner")), None);
    assert_eq!(runtime.wasm_faults().next(), None);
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
