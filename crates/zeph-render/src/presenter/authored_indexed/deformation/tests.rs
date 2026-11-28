use std::time::Duration;

use glam::{Mat3, Mat4};
use zeph_rhi::Extent;

use crate::{
    Geometry,
    settings::{FoliageDensityMode, SettingsLayers, SettingsPatch},
};

use super::{super::tests::assert_same_bake, *};

const SCENE: &[u8] = br#"{
    "version":1,"title":"Preview","default_scene":"preview",
    "scenes":[{"id":"preview","title":"Preview","background":[0,0,0],
        "hdr":{"sun_direction":[0.3,1.0,0.2],"shadow_cascades":{}},
        "geometry":{"type":"entities","editor_states":{"hidden":{"hidden":true}},
            "entities":[
                {"id":"parent","name":"Parent","transform":{
                    "translation":[0.125,0.25,0.125],"rotation_degrees":[0,33,12],"scale":[1.25,0.9,1.5]}},
                {"id":"branch","name":"Branch","parent":"parent"},
                {"id":"prop","name":"Prop","parent":"branch","visual":{"type":"cube"},
                    "components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":0.1,"z":0.2}},
                                  {"type":"zeph/foliage-wind","version":1,
                                   "fields":{"x":0.07,"z":0.1,"frequency":1.0}},
                                  {"type":"zeph/foliage-density","version":1,
                                   "fields":{"near":1.0,"far":2.0,"far_density":0.0}}]},
                {"id":"hidden","name":"Hidden","parent":"branch","visual":{"type":"cube"},
                    "transform":{"translation":[100,0,0]}},
                {"id":"peer","name":"Peer","visual":{"type":"cube"},"transform":{"translation":[-3,0,0]}}
            ]}}]
}"#;
const EXTENT: Extent = Extent {
    width: 960,
    height: 600,
};
const TIME: Duration = Duration::from_millis(437);

type ShadowMatrix = [[f32; 4]; 4];

fn transforms(project: &mut Project) -> &mut EntityScene {
    let Geometry::Entities(scene) = &mut project.scenes[0].geometry else {
        unreachable!();
    };
    scene
}

fn sampled_world(renderer: &SceneRenderer, id: &str) -> Mat4 {
    let (entity, _) = renderer
        .authored_geometry
        .as_ref()
        .unwrap()
        .entities()
        .find(|&(_, name)| name == id)
        .unwrap();
    renderer
        .runtime
        .as_ref()
        .unwrap()
        .extracted_transform(entity)
        .unwrap()
}

fn sample(renderer: &mut SceneRenderer, project: &Project) -> Result<(ShadowMatrix, ShadowMatrix)> {
    let frame = renderer.frame_at_current_pose(project, EXTENT, TIME)?;
    frame.visibility.unwrap().validate()?;
    let uniforms = frame.lighting.unwrap().uniforms;
    Ok((uniforms.light_matrix, uniforms.shadow_cascades.far_matrix))
}

#[test]
fn indexed_deformation_matches_rebuild_for_parented_rotation_scale_and_restore() -> Result<()> {
    let mut project = Project::read_manifest(SCENE)?;
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    renderer.capture_viewport_projection(true);
    let full = SettingsPatch {
        foliage_density: Some(FoliageDensityMode::Full),
        ..Default::default()
    };
    let settings = SettingsLayers {
        launch: Some(&full),
        ..Default::default()
    }
    .effective();
    renderer.apply_runtime_effects(settings);
    sample(&mut renderer, &project)?;
    assert!(renderer.begin_indexed_deformation(&project, &["branch"])?);
    for (yaw, x_scale, fast) in [
        (17.0, 1.0, true),
        (23.0, 1.2, true),
        (33.0, -0.8, false),
        (0.0, 1.0, false),
    ] {
        let prior = renderer.authored_indexed.as_ref().unwrap().mesh.clone();
        let branch = &mut transforms(&mut project).entities[1].transform;
        branch.rotation_degrees[1] = yaw;
        branch.scale[0] = x_scale;
        assert!(renderer.update_indexed_deformation(&project)?);
        let mesh = &renderer.authored_indexed.as_ref().unwrap().mesh;
        let singleton = renderer
            .indexed_deformation
            .as_ref()
            .unwrap()
            .singleton
            .is_some();
        if fast {
            assert!(singleton);
            assert!(std::ptr::eq(
                mesh.wide_indices().unwrap(),
                prior.wide_indices().unwrap()
            ));
            assert!(mesh.authored_vertex_copies(&prior).is_some());
        } else {
            assert!(!singleton);
        }
        assert_eq!(renderer.simulation_elapsed(), TIME);
        let mut rebuilt = SceneRenderer::authored(&project, 0)?;
        rebuilt.apply_runtime_effects(settings);
        assert!(renderer.authored_pick_frame(EXTENT).is_none());
        for id in ["branch", "prop", "hidden"] {
            assert_eq!(
                sampled_world(&renderer, id)
                    .to_cols_array()
                    .map(f32::to_bits),
                sampled_world(&rebuilt, id)
                    .to_cols_array()
                    .map(f32::to_bits),
            );
        }
        assert_eq!(
            Mat3::from_mat4(sampled_world(&renderer, "prop"))
                .determinant()
                .signum(),
            x_scale.signum(),
        );
        assert_eq!(
            sample(&mut renderer, &project)?,
            sample(&mut rebuilt, &project)?
        );
        let batch = renderer.authored_indexed.as_ref().unwrap();
        let expected = rebuilt.authored_indexed.as_ref().unwrap();
        assert_same_bake(batch, expected);
        assert_eq!(batch.instances.len(), 2);
        assert!(!batch.instances.has_camera_distances());
        assert!(
            batch
                .instances
                .as_slice()
                .iter()
                .map(|p| p.center_half_size.map(f32::to_bits))
                .eq(expected
                    .instances
                    .as_slice()
                    .iter()
                    .map(|p| p.center_half_size.map(f32::to_bits)))
        );
        let authored = renderer.authored_geometry.as_ref().unwrap();
        let prop = batch
            .picks
            .iter()
            .find(|p| authored.name(p.entity) == Some("prop"))
            .unwrap();
        let [x, y, z, _] = batch.instances.as_slice()[prop.slot].center_half_size;
        let cursor = renderer
            .captured_viewport_projection()
            .unwrap()
            .project([x, y, z])
            .unwrap();
        assert_eq!(
            renderer.authored_pick_frame(EXTENT).unwrap().pick(cursor),
            Some("prop")
        );
        assert_eq!(
            rebuilt.authored_pick_frame(EXTENT).unwrap().pick(cursor),
            Some("prop")
        );
    }
    renderer.end_indexed_deformation();
    assert!(!renderer.update_indexed_deformation(&project)?);
    Ok(())
}

#[test]
fn indexed_singleton_deformation_falls_back_when_transforms_join_or_split_groups() -> Result<()> {
    let mut project = Project::read_manifest(SCENE)?;
    let scene = transforms(&mut project);
    let mut twin = scene.entities[4].clone();
    twin.id = "twin".into();
    twin.transform.translation[0] = -9.0;
    twin.transform.scale = [2.0; 3];
    scene.entities.push(twin);
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    sample(&mut renderer, &project)?;
    assert!(renderer.begin_indexed_deformation(&project, &["peer"])?);
    assert!(
        renderer
            .indexed_deformation
            .as_ref()
            .unwrap()
            .singleton
            .is_some()
    );
    for scale in [2.0, 3.0] {
        transforms(&mut project).entities[4].transform.scale = [scale; 3];
        assert!(renderer.update_indexed_deformation(&project)?);
        assert!(
            renderer
                .indexed_deformation
                .as_ref()
                .unwrap()
                .singleton
                .is_none()
        );
        let mut rebuilt = SceneRenderer::authored(&project, 0)?;
        assert_eq!(
            sample(&mut renderer, &project)?,
            sample(&mut rebuilt, &project)?
        );
        assert_same_bake(
            renderer.authored_indexed.as_ref().unwrap(),
            rebuilt.authored_indexed.as_ref().unwrap(),
        );
    }
    Ok(())
}

#[test]
fn indexed_deformation_rejects_stale_sources_and_preserves_pose_on_pack_error() -> Result<()> {
    let mut project = Project::read_manifest(SCENE)?;
    let different = Project::read_manifest(SCENE)?;
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    assert!(!renderer.begin_indexed_deformation(&different, &["branch"])?);
    assert!(!SceneRenderer::new(&project, 0)?.begin_indexed_deformation(&project, &["branch"])?);
    assert!(!renderer.begin_indexed_deformation(&project, &["hidden"])?);
    sample(&mut renderer, &project)?;
    let prior = sampled_world(&renderer, "prop");
    let prior_peer = sampled_world(&renderer, "peer");
    let batch = renderer.authored_indexed.as_ref().unwrap();
    let old_mesh = batch.mesh.clone();
    let old_placements = batch.instances.clone();
    assert!(renderer.begin_indexed_deformation(&project, &["peer", "branch"])?);
    assert!(!renderer.update_indexed_deformation(&different)?);
    assert!(renderer.update_indexed_deformation(&project)?);
    let scene = transforms(&mut project);
    scene.entities[1].transform.scale = [1.0e-30; 3];
    scene.entities[4].transform.translation = [5.0, 0.0, 0.0];
    let error = renderer.update_indexed_deformation(&project).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("singular authored indexed transform")
    );
    assert_eq!(sampled_world(&renderer, "prop"), prior);
    assert_eq!(sampled_world(&renderer, "peer"), prior_peer);
    sample(&mut renderer, &project)?;
    assert_eq!(sampled_world(&renderer, "prop"), prior);
    assert_eq!(sampled_world(&renderer, "peer"), prior_peer);
    let batch = renderer.authored_indexed.as_ref().unwrap();
    assert!(batch.mesh.same_allocation(&old_mesh));
    assert!(batch.instances.same_allocation(&old_placements));
    Ok(())
}
