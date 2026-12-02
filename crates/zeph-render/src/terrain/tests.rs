use std::time::Duration;

use glam::Vec4;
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
    let mut terrain = terrain();
    terrain.layers.push(TerrainLayer::new(
        "Moss".into(),
        [0.16, 0.32, 0.12],
        0.75,
        terrain.heights.len(),
    ));
    terrain.paint(
        0,
        TerrainBrush {
            center: [10.0, -4.0],
            radius: 3.0,
            amount: 0.8,
        },
    )?;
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

#[test]
fn terrain_layers_round_trip_with_legacy_manifest_support() -> Result<()> {
    let mut terrain = terrain();
    assert!(serde_json::to_value(&terrain)?.get("layers").is_none());
    let legacy = Project::read_manifest(manifest(&terrain)?.as_slice())?;
    assert_eq!(
        legacy.scenes[0].entities().unwrap().terrain.as_ref(),
        Some(&terrain)
    );

    let mut layer = TerrainLayer::new("Forêt".into(), [0.12, 0.23, 0.07], 0.65, 4);
    layer.weights = vec![0.0, 0.5, 0.25, 1.0];
    let color_layer = serde_json::to_value(&layer)?;
    assert!(color_layer.get("base_color_texture").is_none());
    assert!(color_layer.get("tile_size").is_none());
    let restored_layer: TerrainLayer = serde_json::from_value(color_layer)?;
    assert_eq!(restored_layer.tile_size, [2.0; 2]);
    assert_eq!(restored_layer, layer);
    terrain.layers.push(layer);
    let saved = Project::read_manifest(manifest(&terrain)?.as_slice())?;
    assert_eq!(
        saved.scenes[0].entities().unwrap().terrain.as_ref(),
        Some(&terrain)
    );
    Ok(())
}

#[test]
fn terrain_texture_fields_round_trip_and_validate_without_changing_geometry() -> Result<()> {
    let mut terrain = terrain();
    let base_mesh = terrain.mesh();
    let mut layer = TerrainLayer::new("Dirt".into(), [1.0; 3], 0.8, 4);
    layer.base_color_texture = Some(zeph_asset::AssetId::parse("texture/dirt")?);
    layer.tile_size = [1.25, 3.75];
    terrain.layers.push(layer.clone());
    let project = Project::read_manifest(manifest(&terrain)?.as_slice())?;
    let loaded = project.scenes[0]
        .entities()
        .unwrap()
        .terrain
        .as_ref()
        .unwrap();
    assert_eq!(loaded.layers[0], layer);
    assert_eq!(loaded.mesh(), base_mesh);

    for size in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::from_bits(1)] {
        terrain.layers[0].tile_size = [1.0, size];
        assert!(terrain.validate().is_err());
    }
    let tiny_size = 5.4e-39_f32;
    assert!(tiny_size.recip().is_finite());
    terrain.layers[0].tile_size = [1.0, tiny_size];
    assert!(terrain.validate().is_err());
    terrain.layers[0] = layer;
    terrain.layers[0].base_color_texture = Some(zeph_asset::AssetId::parse("mesh/dirt")?);
    assert!(terrain.validate().is_err());
    Ok(())
}

#[test]
fn terrain_paint_blends_with_shared_falloff_and_erases_only_the_selected_layer() -> Result<()> {
    let mut terrain = terrain();
    let before = terrain.mesh();
    terrain.layers = vec![
        TerrainLayer {
            weights: vec![1.0; 4],
            ..TerrainLayer::new("Moss".into(), [0.0, 0.4, 0.0], 0.75, 4)
        },
        TerrainLayer::new("Stone".into(), [0.5; 3], 0.5, 4),
    ];
    let brush = TerrainBrush {
        center: [10.0, -4.0],
        radius: 4.0,
        amount: 0.5,
    };
    terrain.paint(1, brush)?;
    assert_eq!(&terrain.layers[0].weights[..3], &[0.5, 0.75, 0.75]);
    assert_eq!(&terrain.layers[1].weights[..3], &[0.5, 0.25, 0.25]);
    for index in 0..4 {
        assert_eq!(
            terrain.layers[0].weights[index] + terrain.layers[1].weights[index],
            1.0
        );
    }

    terrain.paint(
        1,
        TerrainBrush {
            radius: 2.0,
            amount: -1.0,
            ..brush
        },
    )?;
    assert_eq!(&terrain.layers[0].weights[..3], &[0.5, 0.75, 0.75]);
    assert_eq!(&terrain.layers[1].weights[..3], &[0.0, 0.25, 0.25]);
    assert_eq!(terrain.mesh(), before);
    terrain.validate()?;
    Ok(())
}

#[test]
fn terrain_paint_validates_brush_and_layer_data_before_editing() -> Result<()> {
    let mut terrain = terrain();
    terrain.layers = vec![TerrainLayer::new("Stone".into(), [0.5; 3], 0.5, 4); 2];
    let before = terrain.clone();
    let brush = TerrainBrush {
        center: [10.0, -4.0],
        radius: 1.0,
        amount: 1.0,
    };
    for (layer, invalid) in [
        (2, brush),
        (
            0,
            TerrainBrush {
                amount: 1.01,
                ..brush
            },
        ),
        (
            0,
            TerrainBrush {
                amount: f32::NAN,
                ..brush
            },
        ),
        (
            0,
            TerrainBrush {
                radius: 0.0,
                ..brush
            },
        ),
        (
            0,
            TerrainBrush {
                center: [f32::INFINITY, 0.0],
                ..brush
            },
        ),
    ] {
        assert!(terrain.paint(layer, invalid).is_err());
        assert_eq!(terrain, before);
    }

    let layer = before.layers[0].clone();
    for invalid in [
        TerrainLayer {
            name: " ".into(),
            ..layer.clone()
        },
        TerrainLayer {
            name: "Stone\nPath".into(),
            ..layer.clone()
        },
        TerrainLayer {
            name: "界".repeat(65),
            ..layer.clone()
        },
        TerrainLayer {
            color: [f32::NAN; 3],
            ..layer.clone()
        },
        TerrainLayer {
            roughness: -0.5,
            ..layer.clone()
        },
        TerrainLayer {
            weights: vec![0.0; 3],
            ..layer.clone()
        },
        TerrainLayer {
            weights: vec![f32::INFINITY; 4],
            ..layer.clone()
        },
    ] {
        terrain.layers[0] = invalid;
        assert!(terrain.paint(0, brush).is_err());
        assert_eq!(terrain.layers[1], layer);
    }

    terrain = before.clone();
    terrain.layers[0].weights[0] = 0.75;
    terrain.layers[1].weights[0] = 0.5;
    let invalid = terrain.clone();
    assert!(terrain.paint(0, brush).is_err());
    assert_eq!(terrain, invalid);

    terrain = before;
    terrain.layers.resize(MAX_TERRAIN_LAYERS + 1, layer);
    assert!(terrain.validate().is_err());
    Ok(())
}

#[test]
fn terrain_paint_remains_valid_across_repeated_strokes() -> Result<()> {
    let mut terrain = terrain();
    terrain.layers = vec![
        TerrainLayer {
            weights: vec![0.25 + f32::EPSILON; 4],
            ..TerrainLayer::new("Grass".into(), [1.0; 3], 1.0, 4)
        };
        MAX_TERRAIN_LAYERS
    ];
    terrain.validate()?;
    for stroke in 0..1024 {
        terrain.paint(
            stroke % MAX_TERRAIN_LAYERS,
            TerrainBrush {
                center: [10.0, -4.0],
                radius: 4.0,
                amount: 1e-6,
            },
        )?;
    }
    let mut lighting = Vec::new();
    TerrainMesh::new(&terrain)?.append_lighting(&mut lighting);
    assert!(lighting.iter().all(|vertex| {
        (0.0..=1.0).contains(&vertex.roughness)
            && vertex
                .albedo_metallic
                .iter()
                .all(|value| (0.0..=1.0).contains(value))
    }));
    Ok(())
}

#[test]
fn terrain_resize_preserves_the_shared_height_and_paint_coordinates() -> Result<()> {
    let mut terrain = terrain();
    terrain.layers = vec![TerrainLayer {
        weights: vec![0.25, 0.5, 0.75, 1.0],
        ..TerrainLayer::new("Stone".into(), [0.5; 3], 0.5, 4)
    }];
    terrain.resize_samples(3, 3)?;
    assert_eq!(
        terrain.heights,
        [0.0, 2.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 0.0]
    );
    assert_eq!(
        terrain.layers[0].weights,
        [0.25, 0.5, 0.0, 0.75, 1.0, 0.0, 0.0, 0.0, 0.0]
    );
    terrain.resize_samples(2, 2)?;
    assert_eq!(terrain.heights, [0.0, 2.0, 4.0, 0.0]);
    assert_eq!(terrain.layers[0].weights, [0.25, 0.5, 0.75, 1.0]);

    let before = terrain.clone();
    assert!(terrain.resize_samples(MAX_SAMPLES + 1, 2).is_err());
    assert_eq!(terrain, before);
    terrain.layers[0].weights.pop();
    let invalid = terrain.clone();
    assert!(terrain.resize_samples(3, 3).is_err());
    assert_eq!(terrain, invalid);
    Ok(())
}

#[test]
fn terrain_standard_and_hdr_share_painted_surface_factors() -> Result<()> {
    let mut terrain = terrain();
    let original = TerrainMesh::new(&terrain)?;
    let layer_color = [0.6, 0.4, 0.2];
    terrain
        .layers
        .push(TerrainLayer::new("Stone".into(), layer_color, 0.3, 4));
    assert!(TerrainMesh::new(&terrain)?.same_lighting_geometry(&original));
    terrain.paint(
        0,
        TerrainBrush {
            center: [10.0, -4.0],
            radius: 2.0,
            amount: 0.5,
        },
    )?;
    let mut painted = TerrainMesh::new(&terrain)?;
    assert!(painted.world_triangles().eq(original.world_triangles()));
    assert_eq!(
        painted.lighting_vertex_count(),
        original.lighting_vertex_count()
    );
    let view = View {
        clip: Mat4::IDENTITY,
        eye: Vec3::Y,
        view_depth: Vec4::ZERO,
        level_back: glam::Vec3::Z,
        style: ViewStyle::Standard,
        orthographic: false,
    };
    let mut standard = Vec::new();
    painted.append(view, &mut standard);
    let mut hdr = Vec::new();
    painted.append_lighting(&mut hdr);
    let mut base_hdr = Vec::new();
    original.append_lighting(&mut base_hdr);
    let expected = Vec3::from_array(terrain.low_color) * 0.5 + Vec3::from_array(layer_color) * 0.5;
    assert_eq!(hdr[0].albedo_metallic, expected.extend(0.0).to_array());
    assert_eq!(hdr[0].roughness, BASE_ROUGHNESS * 0.5 + 0.3 * 0.5);
    assert_eq!(hdr[1..], base_hdr[1..]);
    assert_eq!(standard.len(), hdr.len());
    for (standard, hdr) in standard.iter().zip(&hdr) {
        assert_eq!(standard.color[..3], hdr.albedo_metallic[..3]);
        assert_eq!(standard.normal_roughness[3], 1.0 + hdr.roughness);
    }
    let mut normals = Vec::new();
    painted.append(
        View {
            style: ViewStyle::WorldNormals,
            ..view
        },
        &mut normals,
    );
    assert!(
        normals
            .iter()
            .all(|vertex| vertex.normal_roughness[3] == -1.0)
    );

    terrain.layers[0].roughness = 0.8;
    assert!(!TerrainMesh::new(&terrain)?.same_lighting_geometry(&painted));
    Ok(())
}
