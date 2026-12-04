use std::time::Duration;

use serde_json::{Value, json};
use zeph_rhi::{Extent, ResidentVisibilityInstances};

use super::{DecalScene, ProjectedVertex, SurfaceKind};
use crate::{
    EntityTransform, Project, SceneRenderer,
    editing::{EditCommand, EditSession},
};

struct Sample {
    local_bounds: [f32; 4],
    distant_bounds: [f32; 4],
    dirty: Vec<bool>,
    decals: [Vec<ProjectedVertex>; 2],
    rebuilds: usize,
}

fn sample(renderer: &mut SceneRenderer, project: &Project, millis: u64) -> anyhow::Result<Sample> {
    let extent = Extent {
        width: 640,
        height: 400,
    };
    let frame = renderer.frame_at_current_pose(project, extent, Duration::from_millis(millis))?;
    let mut bounds = frame
        .visibility_instances()
        .unwrap()
        .iter()
        .map(|instance| instance.center_half_size);
    let local_bounds = bounds
        .clone()
        .find(|pose| pose[0].abs() < 1.0 || (7.0..=9.0).contains(&pose[0]))
        .unwrap();
    let distant_bounds = bounds.find(|pose| pose[0] > 100.0).unwrap();
    let mut submitted = [0; 2];
    for range in frame.indexed_sprite_ranges {
        if let SurfaceKind::Decal(index) = range.kind {
            submitted[index] += (range.end - range.start) as usize;
        }
    }
    let decals = renderer.decals.as_ref().unwrap();
    let projected = [projected_vertices(decals, 0), projected_vertices(decals, 1)];
    assert_eq!(submitted, [projected[0].len(), projected[1].len()]);
    Ok(Sample {
        local_bounds,
        distant_bounds,
        dirty: decals.indexed_receivers.as_ref().unwrap().dirty.clone(),
        decals: projected,
        rebuilds: decals.rebuilds,
    })
}

fn projected_vertices(decals: &DecalScene, projector: usize) -> Vec<ProjectedVertex> {
    let Some((_, range, _)) = decals
        .ranges
        .iter()
        .find(|(index, _, _)| *index == projector)
    else {
        return Vec::new();
    };
    decals.triangles[range.clone()]
        .iter()
        .flat_map(|triangle| triangle.vertices)
        .collect()
}

fn assert_local_projection(sample: &Sample, wave: f32, min_x: f32) {
    let expected_bounds = [0.75 * wave, 0.0, 0.25 * wave, 0.25];
    assert!(
        sample
            .local_bounds
            .iter()
            .zip(expected_bounds)
            .all(|(actual, expected)| (actual - expected).abs() < 1e-6)
    );
    let vertices = &sample.decals[0];
    assert!(!vertices.is_empty());
    let min = vertices
        .iter()
        .map(|vertex| vertex.position.x)
        .fold(f32::INFINITY, f32::min);
    assert!((min - min_x).abs() < 1e-6);
    assert!(vertices.iter().all(|vertex| {
        let point = vertex.position;
        (point.z - (expected_bounds[2] + 0.25)).abs() < 1e-6
            && point.x <= 0.625 + 1e-6
            && point.y.abs() <= 0.125 + 1e-6
    }));
}

const WIND_DECALS: &[u8] = br#"{
          "version":1,"title":"Wind decals","default_scene":"main",
          "scenes":[{"id":"main","title":"Wind decals","background":[0,0,0],"hdr":{},
            "geometry":{"type":"entities","entities":[
              {"id":"wind-local","name":"Wind local","visual":{"type":"cube"},
                "transform":{"scale":[0.25,0.25,0.25]},"components":[
                  {"type":"zeph/foliage-wind","version":1,"fields":{"x":0.75,"z":0.25,"frequency":1.0}}
                ]},
              {"id":"still","name":"Still","visual":{"type":"cube"},
                "transform":{"translation":[3,0,0],"scale":[0.25,0.25,0.25]}},
              {"id":"wind-far","name":"Wind far","visual":{"type":"cube"},
                "transform":{"translation":[120,0,0],"scale":[0.25,0.25,0.25]},"components":[
                  {"type":"zeph/foliage-wind","version":1,"fields":{"x":0.75,"z":0.25,"frequency":0.5}}
                ]},
              {"id":"local-stencil","name":"Local stencil",
                "transform":{"translation":[0.5,0,0.25],"scale":[0.125,0.125,0.5]},"components":[
                  {"type":"zeph/projected-decal","version":1,"fields":{"texture":"texture/stencil"}}
                ]},
              {"id":"static-stencil","name":"Static stencil",
                "transform":{"translation":[3,0,0.25],"scale":[0.125,0.125,0.5]},"components":[
                  {"type":"zeph/projected-decal","version":1,"fields":{"texture":"texture/stencil"}}
                ]}
            ]}}]
        }"#;

#[test]
fn indexed_wind_decals_follow_the_drawn_pose_and_reuse_other_projectors() -> anyhow::Result<()> {
    let edit = EditSession::read_manifest(WIND_DECALS)?;
    let project = edit.project();
    let mut renderer = SceneRenderer::authored(project, 0)?;

    let initial = sample(&mut renderer, project, 0)?;
    assert_local_projection(&initial, 0.699_978_9, 0.375);
    assert_eq!(initial.dirty, [true, true]);
    assert!(!initial.decals[1].is_empty());

    let moved = sample(&mut renderer, project, 125)?;
    assert_local_projection(&moved, 0.999_949_7, 0.75 * 0.999_949_7 - 0.25);
    assert_eq!(moved.dirty, [true, false]);
    assert_eq!(moved.decals[1], initial.decals[1]);
    assert_eq!(moved.rebuilds, initial.rebuilds + 1);

    let departed = sample(&mut renderer, project, 500)?;
    assert!(departed.local_bounds[0] + departed.local_bounds[3] < 0.375);
    assert!(departed.decals[0].is_empty());
    assert_eq!(departed.dirty, [true, false]);
    assert_eq!(departed.decals[1], initial.decals[1]);

    let returned = sample(&mut renderer, project, 1_000)?;
    assert_eq!(returned.dirty, [true, false]);
    assert_eq!(returned.decals, initial.decals);
    let distant_only = sample(&mut renderer, project, 2_000)?;
    assert_eq!(distant_only.local_bounds, returned.local_bounds);
    assert_ne!(distant_only.distant_bounds, returned.distant_bounds);
    assert_eq!(distant_only.dirty, [false, false]);
    assert_eq!(distant_only.decals, returned.decals);
    assert_eq!(distant_only.rebuilds, returned.rebuilds);
    Ok(())
}

fn remote_wind_manifest() -> anyhow::Result<Value> {
    let mut manifest: Value = serde_json::from_slice(WIND_DECALS)?;
    manifest["scenes"][0]["geometry"]["entities"][0]["transform"]["translation"] = json!([8, 0, 0]);
    Ok(manifest)
}

fn resident(renderer: &SceneRenderer) -> &ResidentVisibilityInstances {
    renderer
        .authored_indexed
        .as_ref()
        .unwrap()
        .decal_instances()
}

#[test]
fn indexed_wind_decal_envelope_refreshes_for_preview_and_cancel() -> anyhow::Result<()> {
    let mut edit = EditSession::read_manifest(remote_wind_manifest()?.to_string().as_bytes())?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let remote = sample(&mut renderer, edit.project(), 0)?;
    assert!(remote.local_bounds[0] > 8.0 && remote.decals[0].is_empty());
    let initial_resident = resident(&renderer).clone();

    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["wind-local"])?);
    edit.preview_transaction([EditCommand::SetEntityTransform {
        scene: "main".into(),
        entity: "wind-local".into(),
        transform: EntityTransform {
            scale: [0.25; 3],
            ..EntityTransform::default()
        },
    }])?;
    renderer.update_indexed_translation(edit.project())?;
    let entered = sample(&mut renderer, edit.project(), 0)?;
    assert!(resident(&renderer).shares_static_poses(&initial_resident));
    assert_local_projection(&entered, 0.699_978_9, 0.375);
    assert_eq!(entered.dirty, [true, false]);
    assert_eq!(entered.decals[1], remote.decals[1]);

    edit.cancel_transaction()?;
    renderer.finish_indexed_translation(edit.project())?;
    let restored = sample(&mut renderer, edit.project(), 0)?;
    assert!(resident(&renderer).shares_static_poses(&initial_resident));
    assert_eq!(restored.local_bounds, remote.local_bounds);
    assert_eq!(restored.dirty, [true, false]);
    assert_eq!(restored.decals, remote.decals);
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn indexed_wind_decal_envelope_refreshes_for_luau_translation() -> anyhow::Result<()> {
    use std::fs;
    use zeph_asset::{AssetId, AssetKind, Texture, encode};

    let trial = tempfile::tempdir()?;
    let scripts = trial.path().join("assets/script");
    let textures = trial.path().join("assets/texture");
    fs::create_dir_all(&scripts)?;
    fs::create_dir_all(&textures)?;
    fs::write(
        scripts.join("move.luau"),
        r#"local position = property("zeph/transform", "translation")
        return function(tick)
            if tick == 1 then
                position:set({x=0, y=0, z=0})
            elseif tick == 2 then
                position:set({x=8, y=0, z=0})
            end
            return {}
        end"#,
    )?;
    fs::write(
        textures.join("stencil.zasset"),
        encode(
            &AssetId::parse("texture/stencil")?,
            AssetKind::Texture,
            Texture::SCHEMA_VERSION,
            &[],
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../zeph-asset/tests/fixtures/odd-uastc.ktx2"
            )),
        )?,
    )?;
    let mut manifest = remote_wind_manifest()?;
    manifest["scenes"][0]["geometry"]["entities"][0]["components"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"zeph/luau-script","version":1,"fields":{"source":"script/move"}}));
    let project = Project::read_with_assets(trial.path(), manifest.to_string().as_bytes())?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let remote = sample(&mut renderer, &project, 0)?;
    assert!(remote.local_bounds[0] > 8.0 && remote.decals[0].is_empty());
    let initial_resident = resident(&renderer).clone();

    let entered = sample(&mut renderer, &project, 17)?;
    assert!(resident(&renderer).shares_static_poses(&initial_resident));
    assert_local_projection(&entered, 0.772_127_4, 0.375);
    assert_eq!(entered.dirty, [true, false]);
    assert_eq!(entered.decals[1], remote.decals[1]);

    let restored = sample(&mut renderer, &project, 34)?;
    assert!(resident(&renderer).shares_static_poses(&initial_resident));
    assert!(restored.local_bounds[0] > 8.0);
    assert_eq!(restored.dirty, [true, false]);
    assert_eq!(restored.decals, remote.decals);
    assert!(renderer.entity_script_fault("wind-local").is_none());
    Ok(())
}
