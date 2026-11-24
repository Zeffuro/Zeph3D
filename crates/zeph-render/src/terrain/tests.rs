use std::time::Duration;

use serde_json::json;
use zeph_rhi::Extent;

use crate::{
    EditorCamera, EditorProjection, Project, SceneRenderer, ViewportProjection,
    editing::{EditCommand, EditSession},
};

use super::*;

fn terrain() -> TerrainSettings {
    TerrainSettings {
        origin: [10.0, 5.0, -4.0],
        cell_size: 2.0,
        width: 2,
        depth: 2,
        heights: vec![0.0, 2.0, 4.0, 0.0],
        ..Default::default()
    }
}

fn manifest(terrain: &TerrainSettings) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&json!({
        "version": 1, "title": "Terrain", "default_scene": "terrain",
        "scenes": [{"id":"terrain","title":"Terrain","background":[0,0,0],
                    "geometry":{"type":"entities","entities": [],"terrain": terrain}}]
    }))?)
}

#[test]
fn rendered_picking_and_native_collision_use_the_same_two_planes() -> Result<()> {
    let terrain = terrain();
    let project = Project::read_manifest(manifest(&terrain)?.as_slice())?;
    let scene = &project.scenes[0];
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    let mut world = PhysicsWorld3d::new(Vec3::ZERO, 1.0 / 60.0)?;
    let body = terrain.insert_collider(&mut world, 1)?;
    world.step();
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut camera = EditorCamera::for_scene(scene);
    camera.orbit(0.0, -0.65)?;
    for mode in [
        EditorProjection::Perspective,
        EditorProjection::Orthographic,
    ] {
        camera.set_projection(mode)?;
        let frame = renderer.frame_at_current_pose_with_camera(
            &project,
            extent,
            Duration::ZERO,
            &camera,
        )?;
        assert_eq!(frame.vertex_count(), 6);
        frame.with_frame(None, |frame| frame.validate())?;
        let projection = ViewportProjection::new(extent, camera.view(extent, scene.style).clip);
        for ([x, z], expected) in [
            ([10.5, -3.4], 6.7),
            ([11.5, -2.5], 6.5),
            ([11.0, -3.0], 8.0),
        ] {
            let height = terrain.surface_height([x, z]).unwrap();
            assert!((height - expected).abs() < 1e-5);
            let hit = world
                .raycast(Vec3::new(x, 15.0, z), Vec3::NEG_Y, 20.0, 1)?
                .unwrap();
            assert_eq!(hit.body, body);
            assert!((hit.position.y - expected).abs() < 1e-5);
            assert!(hit.normal.y > 0.0);
            let point = [x, height, z];
            let pixel = projection.project(point).unwrap();
            let picked = renderer.terrain_hit(extent, pixel).unwrap();
            assert!(
                Vec3::from_array(picked).abs_diff_eq(Vec3::from_array(point), 1e-4),
                "{mode:?} picked {picked:?} at {pixel:?}, expected {point:?}"
            );
        }
    }
    assert_eq!(terrain.surface_height([12.0, -2.0]), Some(5.0));
    assert_eq!(terrain.surface_height([12.1, -2.0]), None);
    assert_eq!(terrain.surface_height([f32::NAN, -2.0]), None);
    renderer.invalidate_pick_frame();
    assert!(renderer.terrain_hit(extent, [480.0, 300.0]).is_none());
    Ok(())
}

#[test]
fn sculpt_is_bounded_reversible_and_rejects_malformed_terrain() -> Result<()> {
    let terrain = TerrainSettings::default();
    let mut session = EditSession::read_manifest(manifest(&terrain)?.as_slice())?;
    let original = session.manifest_json()?;
    let sculpt = |amount| EditCommand::SculptTerrain {
        scene: "terrain".into(),
        brush: TerrainBrush {
            center: [0.0, 0.0],
            radius: 1.0,
            amount,
        },
    };
    let surface = |session: &EditSession, xz| {
        session.project().scenes[0]
            .entities()
            .unwrap()
            .terrain
            .as_ref()
            .unwrap()
            .surface_height(xz)
            .unwrap()
    };
    session.begin_transaction()?;
    session.preview_transaction([sculpt(2.0)])?;
    assert_eq!(surface(&session, [0.0, 0.0]), 2.0);
    assert_eq!(surface(&session, [0.5, 0.0]), 1.0);
    assert_eq!(surface(&session, [1.0, 0.0]), 0.0);
    assert!(session.preview_transaction([sculpt(f32::NAN)]).is_err());
    assert_eq!(surface(&session, [0.0, 0.0]), 2.0);
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, original);
    for _ in 0..3 {
        session.execute(sculpt(8.0))?;
    }
    assert_eq!(surface(&session, [0.0, 0.0]), 16.0);
    let saved = session.manifest_json()?;
    let restored = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(restored.manifest_json()?, saved);
    let bad = TerrainSettings {
        width: 1,
        ..terrain
    };
    assert!(
        session
            .execute(EditCommand::SetTerrain {
                scene: "terrain".into(),
                terrain: Some(bad)
            })
            .is_err()
    );
    assert_eq!(session.manifest_json()?, saved);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(surface(&session, [0.5, 0.0]), 8.0);
    Ok(())
}
