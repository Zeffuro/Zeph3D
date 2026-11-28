use std::fs;

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn indexed_script_slots_reuse_gpu_mesh_and_reset_temporal_visibility() -> Result<()> {
    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets/script");
    fs::create_dir_all(&assets)?;
    fs::write(
        assets.join("motion.luau"),
        r#"return function(tick)
            if tick == 1 then return {{1,0.75,0,0}} end
            if tick == 2 then return {}, {visible=false} end
            if tick == 3 then return {}, {visible=true} end
            return {}
        end"#,
    )?;
    fs::write(
        root.path().join("project.json"),
        br#"{
          "version":1,"title":"Script batching","default_scene":"lab",
          "scenes":[{"id":"lab","title":"Lab","background":[0.02,0.02,0.02],
            "projection":"isometric","source_mesh_coordinates":true,
            "hdr":{"local_lights":[{"name":"Spot","position":[0,3,1],"color":[1,1,1],
                "intensity":8,"range":10,"casts_shadows":true,
                "spot":{"direction":[0,-1,-0.25],"inner_degrees":15,"outer_degrees":35}}]},
            "geometry":{"type":"entities","gameplay_values":{"ready":true},"entities":[
                {"id":"driver","name":"Driver",
                 "components":[{"type":"zeph/luau-script","version":1,"fields":{"source":"script/motion"}}]},
                {"id":"cube","name":"Cube","parent":"driver","visual":{"type":"cube"},
                 "transform":{"translation":[0,0.4,0],"scale":[0.4,0.4,0.4]},
                 "components":[{"type":"zeph/foliage-density","version":1,
                      "fields":{"near":16,"far":32,"far_density":0.0}}]},
                {"id":"floor","name":"Floor","visual":{"type":"cube"},
                 "transform":{"translation":[0,-0.12,0],"scale":[3,0.12,2]}}
            ]}}]
        }"#,
    )?;
    let project = Project::load(root.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let extent = Extent {
        width: 480,
        height: 300,
    };
    let mut gpu = WgpuOffscreen::new_with_options(
        extent,
        zeph_rhi::Options {
            anti_aliasing: AntiAliasing::Taa,
            ..Default::default()
        },
    )?;
    println!("Indexed scripts on {}", gpu.adapter_name());
    let mut textures = SceneTextureCache::default();
    scene.prepare_textures_batched(&project, &mut textures, |sources| {
        let prepared = PreparedTextureBatch::new(sources, false, |format| {
            gpu.supports_texture_format(format)
        })?;
        gpu.upload_textures(&prepared.uploads())
    })?;
    let mut images = Vec::new();
    let mut upload_sizes = Vec::new();
    for (time, samples) in [(0, 1), (0, 2), (17, 3), (34, 1), (50, 1), (50, 2)] {
        let frame = scene.frame_at_current_pose(&project, extent, Duration::from_millis(time))?;
        let (pixels, history) = frame.with_textures(&textures, None, |frame| {
            gpu.draw_with_temporal(frame, Some(TemporalInput::Clip(&[])), true, true)
        })?;
        assert_eq!(history, Some(samples), "at {time} ms");
        upload_sizes.push(gpu.indexed_mesh_upload_bytes());
        images.push(pixels.context("missing GPU pixels")?);
    }
    assert!(upload_sizes[0] > 0);
    assert_eq!(upload_sizes[1..], [0; 5]);
    println!("Indexed mesh upload bytes: {upload_sizes:?}");
    assert_ne!(images[0], images[2]);
    assert_ne!(images[2], images[3]);
    assert_ne!(images[3], images[4]);
    assert!(scene.entity_script_fault("driver").is_none());
    Ok(())
}
