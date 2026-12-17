use zeph_asset::{Mesh, MeshPrimitive};
use zeph_scene::{LocalTransform, Runtime};

use super::*;

mod batching;

fn project() -> Result<Project> {
    Project::read_manifest(
        br#"{"version":1,"title":"Indexed fixture","default_scene":"cube","scenes":[
            {"id":"cube","title":"Cube","background":[0,0,0],
              "geometry":{"type":"cube","spin_radians_per_second":0}}
        ]}"#
        .as_slice(),
    )
}

fn instance(runtime: &mut Runtime, visual: Visual, transform: Mat4) -> Result<DrawInstance> {
    let entity = runtime.spawn(None, LocalTransform::default(), None, Some(visual))?;
    Ok(DrawInstance {
        entity,
        visual,
        transform,
    })
}

#[test]
fn authored_indexed_reuses_geometry_and_keeps_pick_order() -> Result<()> {
    let project = project()?;
    let mut runtime = Runtime::default();
    let placements = [
        instance(&mut runtime, Visual::Cube, Mat4::IDENTITY)?,
        instance(
            &mut runtime,
            Visual::Cube,
            Mat4::from_scale(Vec3::splat(2.0)),
        )?,
        instance(
            &mut runtime,
            Visual::Cube,
            Mat4::from_translation(Vec3::X * 5.0),
        )?,
    ];
    let batch = AuthoredIndexed::new(
        &project,
        &[],
        &placements,
        false,
        GeometryReuse::Discard,
        |_| (None, None),
    )?;
    assert_eq!(batch.mesh.material_vertices().unwrap().len(), 48);
    assert_eq!(batch.mesh.wide_indices().unwrap().len(), 72);
    assert_eq!(batch.mesh.draw_group_ends(), [1, 2]);
    assert_eq!(batch.instances.group_ends(), [2, 3]);
    assert_eq!(batch.materials.len(), 1);
    assert_eq!(batch.picks[0].indices, 0..36);
    assert_eq!(batch.picks[1].indices, 36..72);
    assert_eq!(batch.picks[2].indices, 0..36);
    for (pick, placement) in batch.picks.iter().zip(placements) {
        assert_eq!(pick.entity, placement.entity);
    }
    assert_eq!(
        batch.instances.as_slice()[batch.picks[2].slot].center_half_size,
        [5.0, 0.0, 0.0, 1.0]
    );
    assert_eq!(
        batch.caster_bounds(),
        [Vec3::splat(-2.0), Vec3::new(6.0, 2.0, 2.0)]
    );
    Ok(())
}

#[test]
fn authored_singleton_reuses_masked_and_blended_ranges_with_the_same_material() -> Result<()> {
    let mut project = project()?;
    project
        .meshes
        .push(triangle_mesh([Vec3::ZERO, Vec3::X, Vec3::Y])?);
    let mut runtime = Runtime::default();
    let shape = Visual::MaterialMesh {
        mesh: 0,
        material: 0,
    };
    let draws = [instance(&mut runtime, shape, Mat4::IDENTITY)?];
    let mut changed = draws;
    changed[0].transform = Mat4::from_rotation_y(0.7);
    for alpha in [zeph_rhi::AlphaMode::Mask, zeph_rhi::AlphaMode::Blend] {
        let mut material = SurfaceMaterial::constant(MeshMaterial {
            metallic: 0.0,
            roughness: 0.5,
        });
        material.definition.alpha_mode = alpha;
        let materials = [material];
        let pack = |draws: &[DrawInstance]| {
            AuthoredIndexed::new(
                &project,
                &materials,
                draws,
                false,
                GeometryReuse::Retain(None),
                |_| (None, None),
            )
        };
        let mut retained = pack(&draws)?;
        let mut edit = singleton::Singleton::new(&retained, 0, draws[0])?.unwrap();
        let mut changed_material = materials.clone();
        changed_material[0].definition.base_color = [0.2, 0.0, 0.5];
        assert!(
            edit.prepare(&retained, &project, &changed_material, false, &changed)?
                .is_none()
        );
        let update = edit
            .prepare(&retained, &project, &materials, false, &changed)?
            .unwrap();
        edit.apply(&mut retained, update);
        let cold = pack(&changed)?;
        assert_same_bake(&retained, &cold);
        assert_eq!(
            retained.instances.as_slice()[0].center_half_size,
            cold.instances.as_slice()[0].center_half_size
        );
    }
    Ok(())
}

#[test]
fn authored_indexed_mirrored_mesh_reconstructs_both_coordinate_modes() -> Result<()> {
    let mut project = project()?;
    let points = [Vec3::ZERO, Vec3::X, Vec3::Y];
    let mesh = triangle_mesh(points)?;
    let (source_center, scale) = mesh_normalization(&mesh);
    project.meshes.push(mesh);
    let model = Mat4::from_cols(
        Vec3::new(-2.0, 0.0, 1.0).extend(0.0),
        Vec3::new(0.0, 3.0, 0.0).extend(0.0),
        Vec3::Z.extend(0.0),
        Vec3::new(5.0, 7.0, 9.0).extend(1.0),
    );
    let mut runtime = Runtime::default();
    let draw = instance(&mut runtime, Visual::Mesh(0), model)?;
    let normal = (Mat3::from_mat4(model).inverse().transpose() * Vec3::Z).normalize();
    for source_mesh_coordinates in [false, true] {
        let batch = AuthoredIndexed::new(
            &project,
            &[],
            &[draw],
            source_mesh_coordinates,
            GeometryReuse::Discard,
            |_| (None, None),
        )?;
        let packed = batch.mesh.material_vertices().unwrap();
        let indices = batch.mesh.wide_indices().unwrap();
        let [x, y, z, half] = batch.instances.as_slice()[0].center_half_size;
        let center = Vec3::new(x, y, z);
        let [a, b, c] = std::array::from_fn(|corner| {
            let vertex = packed[indices[corner] as usize];
            let source = points[[0, 2, 1][corner]];
            let world = center + Vec3::from_array(vertex.position) * half;
            let model_position = if source_mesh_coordinates {
                source
            } else {
                (source - source_center) * scale
            };
            let expected = model.transform_point3(model_position);
            assert!(world.abs_diff_eq(expected, 1e-6));
            assert!(Vec3::from_slice(&vertex.normal_roughness).abs_diff_eq(normal, 1e-6));
            assert_eq!(vertex.uv, [source.x, source.y]);
            assert_eq!(vertex.color, [0.2, 0.4, 0.6, 1.0]);
            assert_eq!(vertex.surface[0], 0.25);
            assert_eq!(vertex.surface[3], 1.0);
            world
        });
        assert!((b - a).cross(c - a).dot(normal) > 0.0);
    }
    Ok(())
}

fn triangle_mesh(points: [Vec3; 3]) -> Result<Mesh> {
    Mesh::new(vec![MeshPrimitive {
        vertices: points
            .into_iter()
            .map(|position| MeshVertex {
                position: position.to_array(),
                normal: Vec3::Z.to_array(),
                uv: [position.x, position.y],
                color: [0.2, 0.4, 0.6, 1.0],
            })
            .collect(),
        indices: vec![0, 1, 2],
        material: MeshMaterial {
            metallic: 0.25,
            roughness: 0.75,
        },
        sidedness: MeshSidedness::Front,
        uv_sets: None,
    }])
}

#[test]
fn indexed_bake_reuse_matches_full_rebuild_with_changed_basis_and_material() -> Result<()> {
    let other_project = project()?;
    let mut project = project()?;
    project
        .meshes
        .push(triangle_mesh([Vec3::ZERO, Vec3::X, Vec3::Y])?);
    let surface = SurfaceMaterial::constant(MeshMaterial {
        metallic: 0.1,
        roughness: 0.6,
    });
    let mut materials = [SurfaceMaterial::authored(
        surface.definition,
        Some("surface"),
    )];
    let mut runtime = Runtime::default();
    let mesh = Visual::MaterialMesh {
        mesh: 0,
        material: 0,
    };
    let mut placements = [
        instance(&mut runtime, mesh, Mat4::IDENTITY)?,
        instance(&mut runtime, Visual::Cube, Mat4::IDENTITY)?,
        instance(&mut runtime, mesh, Mat4::from_translation(Vec3::Y))?,
    ];
    let build = |materials: &[SurfaceMaterial], placements: &[DrawInstance], reuse| {
        AuthoredIndexed::new(&project, materials, placements, false, reuse, |_| {
            (None, None)
        })
    };
    let first = build(&materials, &placements, GeometryReuse::Retain(None))?;
    assert!(
        GeometryReuse::Retain(Some(&first))
            .prepare(&other_project, false)
            .0
            .is_none()
    );
    assert!(
        GeometryReuse::Retain(Some(&first))
            .prepare(&project, true)
            .0
            .is_none()
    );
    let original = (Shape::try_from(mesh)?, basis_key(Mat3::IDENTITY));
    assert!(
        Geometry::default()
            .append_reused(&first, original, &materials)?
            .is_some()
    );
    placements[0].transform =
        Mat4::from_rotation_y(0.3) * Mat4::from_scale(Vec3::new(-1.0, 1.25, 2.0));
    let second = build(&materials, &placements, GeometryReuse::Retain(Some(&first)))?;
    assert_same_bake(
        &second,
        &build(&materials, &placements, GeometryReuse::Discard)?,
    );

    materials[0].definition.base_color = [0.3, 0.4, 0.5];
    assert!(
        Geometry::default()
            .append_reused(&second, original, &materials)?
            .is_none()
    );
    let third = build(
        &materials,
        &placements,
        GeometryReuse::Retain(Some(&second)),
    )?;
    assert_same_bake(
        &third,
        &build(&materials, &placements, GeometryReuse::Discard)?,
    );
    Ok(())
}

#[test]
fn indexed_bake_shares_indices_until_winding_or_group_offsets_change() -> Result<()> {
    let mut project = project()?;
    project
        .meshes
        .push(triangle_mesh([Vec3::ZERO, Vec3::X, Vec3::Y])?);
    let mut runtime = Runtime::default();
    let mut placements = [
        instance(&mut runtime, Visual::Mesh(0), Mat4::IDENTITY)?,
        instance(&mut runtime, Visual::Cube, Mat4::IDENTITY)?,
        instance(
            &mut runtime,
            Visual::Mesh(0),
            Mat4::from_scale(Vec3::splat(2.0)),
        )?,
    ];
    let build = |placements: &[DrawInstance], reuse| {
        AuthoredIndexed::new(&project, &[], placements, false, reuse, |_| (None, None))
    };
    let same_indices = |a: &AuthoredIndexed, b: &AuthoredIndexed| {
        std::ptr::eq(
            a.mesh.wide_indices().unwrap(),
            b.mesh.wide_indices().unwrap(),
        )
    };
    let first = build(&placements, GeometryReuse::Retain(None))?;
    placements[1].transform = Mat4::from_rotation_y(0.7);
    let rotated = build(&placements, GeometryReuse::Retain(Some(&first)))?;
    assert!(same_indices(&first, &rotated));
    assert_same_bake(&rotated, &build(&placements, GeometryReuse::Discard)?);

    placements[1].transform = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    let reflected = build(&placements, GeometryReuse::Retain(Some(&rotated)))?;
    assert!(!same_indices(&rotated, &reflected));
    assert_same_bake(&reflected, &build(&placements, GeometryReuse::Discard)?);

    placements.swap(0, 1);
    let reordered = build(&placements, GeometryReuse::Retain(Some(&reflected)))?;
    assert!(!same_indices(&reflected, &reordered));
    assert_same_bake(&reordered, &build(&placements, GeometryReuse::Discard)?);

    let shortened = build(&placements[..2], GeometryReuse::Retain(Some(&reordered)))?;
    assert!(!same_indices(&reordered, &shortened));
    assert_same_bake(
        &shortened,
        &build(&placements[..2], GeometryReuse::Discard)?,
    );
    Ok(())
}

pub(super) fn assert_same_bake(actual: &AuthoredIndexed, expected: &AuthoredIndexed) {
    assert_eq!(actual.mesh.wide_indices(), expected.mesh.wide_indices());
    assert_eq!(
        actual.mesh.draw_group_ends(),
        expected.mesh.draw_group_ends()
    );
    assert_eq!(
        actual.instances.group_ends(),
        expected.instances.group_ends()
    );
    assert_eq!(actual.caster_bounds(), expected.caster_bounds());
    let vertex_components = |v: &VisibilityMaterialVertex| {
        v.position
            .into_iter()
            .chain(v.color)
            .chain(v.uv)
            .chain(v.normal_roughness)
            .chain(v.tangent)
            .chain(v.emissive_occlusion)
            .chain(v.surface)
            .chain(v.metal_normal_uv)
            .chain(v.occlusion_emissive_uv)
            .map(f32::to_bits)
    };
    assert!(
        actual
            .mesh
            .material_vertices()
            .unwrap()
            .iter()
            .flat_map(vertex_components)
            .eq(expected
                .mesh
                .material_vertices()
                .unwrap()
                .iter()
                .flat_map(vertex_components))
    );
    assert!(
        actual
            .ranges
            .iter()
            .map(|range| &actual.materials[range.kind.material()].definition)
            .eq(expected
                .ranges
                .iter()
                .map(|range| &expected.materials[range.kind.material()].definition))
    );
}
