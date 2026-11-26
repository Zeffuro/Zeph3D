use zeph_asset::{Mesh, MeshPrimitive};
use zeph_scene::{LocalTransform, Runtime};

use super::*;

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
    let batch = AuthoredIndexed::new(&project, &[], &placements, false, |_| (None, None))?;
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
fn authored_indexed_mirrored_mesh_reconstructs_both_coordinate_modes() -> Result<()> {
    let mut project = project()?;
    let points = [Vec3::ZERO, Vec3::X, Vec3::Y];
    let mesh = Mesh::new(vec![MeshPrimitive {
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
    }])?;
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
        let batch = AuthoredIndexed::new(&project, &[], &[draw], source_mesh_coordinates, |_| {
            (None, None)
        })?;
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
