use zeph_rhi::{
    AuthoredVertexStream, ResidentVisibilityInstances, VisibilityBasisUpdate, VisibilityFrame,
    VisibilityMaterialVertex, VisibilityView,
};

use super::*;
use crate::{AuthoredMaterial, Scene};

fn triangle(scale: f32) -> [VisibilityMaterialVertex; 3] {
    std::array::from_fn(|index| {
        let [x, y] = [[-0.25, -0.25], [0.25, -0.25], [-0.25, 0.25]][index];
        VisibilityMaterialVertex {
            position: [x * scale, y, 0.0],
            color: [1.0; 4],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            uv: [x, y],
            ..Default::default()
        }
    })
}

fn frame_demand(
    mesh: &VisibilityMesh,
    demands: &mut IndexedTextureDemand,
    scene: &Scene,
    ranges: &[SurfaceRange],
    materials: &[SurfaceMaterial],
) -> Result<HashMap<AssetId, f32>> {
    let residents = ResidentVisibilityInstances::new_authored_groups(
        [-0.4, 0.4]
            .into_iter()
            .map(|x| {
                vec![VisibilityInstance {
                    center_half_size: [x, 0.0, 0.5, 1.0],
                    color: [1.0; 4],
                }]
            })
            .collect(),
    )?;
    Ok(
        observe_frame(mesh, &residents, demands, scene, ranges, materials)?
            .into_iter()
            .collect(),
    )
}

fn observe_frame(
    mesh: &VisibilityMesh,
    residents: &ResidentVisibilityInstances,
    demands: &mut IndexedTextureDemand,
    scene: &Scene,
    ranges: &[SurfaceRange],
    materials: &[SurfaceMaterial],
) -> Result<Vec<(AssetId, f32)>> {
    let view = VisibilityView::with_eye(Mat4::IDENTITY.to_cols_array_2d(), [0.0, 0.0, 1.0, 0.0])?;
    let mut draws = Vec::new();
    let mut frame = SceneFrame::new(scene, std::time::Duration::ZERO, &mut draws);
    frame.materials = materials;
    frame.surface_ranges = ranges;
    frame.visibility = Some(VisibilityFrame::with_mesh(view, mesh, residents));
    let mut measured = Vec::new();
    frame.indexed_texture_demand(
        Extent {
            width: 960,
            height: 600,
        },
        demands,
        |id, size| measured.push((id.clone(), size)),
    )?;
    Ok(measured)
}

#[test]
fn indexed_texture_demand_tracks_shared_affine_footprints() -> Result<()> {
    let texture = AssetId::parse("texture/affine")?;
    let material = SurfaceMaterial::authored(
        serde_json::from_value(serde_json::json!({
            "version": 1, "trilinear": true, "base_color_texture": texture,
        }))?,
        None,
    );
    let range = |start| SurfaceRange {
        start,
        end: start + 3,
        kind: SurfaceKind::Material(0),
        separate_uvs: false,
        indexed_solid: false,
    };
    let new_demand = || IndexedTextureDemand {
        textures: HashMap::from([(texture.clone(), [2048, 2048])]),
        ..Default::default()
    };
    let mut demand = new_demand();
    let scene = serde_json::from_value(serde_json::json!({
        "id": "test", "title": "Test", "background": [0.0, 0.0, 0.0],
        "geometry": {"type": "entities", "entities": []},
    }))?;
    let source = triangle(0.75);
    let shared = VisibilityMesh::new_authored(source.to_vec(), vec![0, 1, 2], vec![vec![3]])?;
    let poses = [-0.4, 0.4].map(|x| VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, 1.0],
        color: [1.0; 4],
    });
    let residents = ResidentVisibilityInstances::new_authored_groups(vec![poses.to_vec()])?
        .with_motion_partition([0])?;
    let material = [material];
    let observe = |residents: &ResidentVisibilityInstances, demand: &mut IndexedTextureDemand| {
        observe_frame(&shared, residents, demand, &scene, &[range(0)], &material)
    };
    let original = observe(&residents, &mut demand)?;
    assert_eq!(original.len(), 2);
    assert!(demand.draws[0].affine.is_empty());

    let mut current = residents.clone();
    for (x_scale, y_scale) in [(0.5, 1.0), (1.0, 0.5)] {
        let basis = VisibilityBasis::from_columns([
            [0.0, x_scale, 0.0],
            [-y_scale, 0.0, 0.0],
            [0.0, 0.0, 0.5],
        ])?;
        current = current.with_rest_basis_updates(&[VisibilityBasisUpdate {
            slot: 0,
            bounds: poses[0].center_half_size,
            basis: Some(basis),
        }])?;
        let baked = source.map(|mut vertex| {
            let [x, y, z] = vertex.position;
            vertex.position = [-y * y_scale, x * x_scale, z * 0.5];
            vertex
        });
        let control = VisibilityMesh::new_authored(
            [baked, source].concat(),
            (0..6).collect(),
            vec![vec![3], vec![3]],
        )?;
        let split = ResidentVisibilityInstances::new_authored_groups(
            poses.into_iter().map(|pose| vec![pose]).collect(),
        )?;
        let expected = observe_frame(
            &control,
            &split,
            &mut new_demand(),
            &scene,
            &[range(0), range(3)],
            &material,
        )?;
        let actual = observe(&current, &mut demand)?;
        assert_eq!(actual, expected);
        assert_ne!(actual[0], original[0]);
        assert_eq!(actual[1], original[1]);
        assert_eq!(observe(&current, &mut demand)?, actual);
    }
    let restored = current.with_rest_basis_updates(&[VisibilityBasisUpdate {
        slot: 0,
        bounds: poses[0].center_half_size,
        basis: None,
    }])?;
    assert_eq!(observe(&restored, &mut demand)?, original);
    assert!(demand.draws[0].affine.is_empty());
    Ok(())
}

#[test]
fn indexed_texture_demand_refreshes_after_several_vertex_updates() -> Result<()> {
    let static_id = AssetId::parse("texture/static")?;
    let dynamic_id = AssetId::parse("texture/dynamic")?;
    let materials = [&static_id, &dynamic_id].map(|id| {
        let definition = serde_json::from_value::<AuthoredMaterial>(serde_json::json!({
            "version": 1, "trilinear": true, "base_color_texture": id,
        }))
        .unwrap();
        SurfaceMaterial::authored(definition, None)
    });
    let ranges = [0, 1].map(|index| SurfaceRange {
        start: index * 3,
        end: index * 3 + 3,
        kind: SurfaceKind::Material(index as usize),
        separate_uvs: false,
        indexed_solid: false,
    });
    let textures = HashMap::from([
        (static_id.clone(), [2048, 2048]),
        (dynamic_id.clone(), [2048, 2048]),
    ]);
    let new_demand = || IndexedTextureDemand {
        textures: textures.clone(),
        ..Default::default()
    };
    let mut demand = new_demand();
    let scene = serde_json::from_value::<Scene>(serde_json::json!({
        "id": "test", "title": "Test", "background": [0.0, 0.0, 0.0],
        "geometry": {"type": "entities", "entities": []},
    }))?;
    let first = VisibilityMesh::new_authored(
        [triangle(1.0), triangle(1.0)].concat(),
        (0..6).collect(),
        vec![vec![3], vec![3]],
    )?;
    let original = frame_demand(&first, &mut demand, &scene, &ranges, &materials)?;
    let update = |previous: &VisibilityMesh, scale| -> Result<VisibilityMesh> {
        let mut vertices = AuthoredVertexStream::default();
        vertices.append_from_mesh(previous, 0..3)?;
        for vertex in triangle(scale) {
            vertices.push(vertex)?;
        }
        previous.with_authored_vertices(vertices)
    };
    let midway = update(&first, 0.75)?;
    let next = update(&midway, 0.25)?;
    assert!(next.authored_vertex_copies(&first).is_none());
    assert!(next.shares_material_vertex_span(&first, 0..3));
    assert!(!next.shares_material_vertex_span(&first, 3..6));
    assert!(!next.shares_material_vertex_span(&first, 2..4));
    let updated = frame_demand(&next, &mut demand, &scene, &ranges, &materials)?;
    assert_eq!(
        updated,
        frame_demand(&next, &mut new_demand(), &scene, &ranges, &materials)?
    );
    assert_eq!(updated[&static_id], original[&static_id]);
    assert!(updated[&dynamic_id] < original[&dynamic_id]);

    let reindexed = next.with_authored_triangle_updates([(3..6, &[0, 1, 2][..])])?;
    let updated = frame_demand(&reindexed, &mut demand, &scene, &ranges, &materials)?;
    assert_eq!(
        updated,
        frame_demand(&reindexed, &mut new_demand(), &scene, &ranges, &materials)?
    );
    assert_eq!(updated, original);
    Ok(())
}
