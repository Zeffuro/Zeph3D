use glam::{Quat, Vec4};
use zeph_rhi::{AlphaMode, Extent};

use super::*;
use crate::{RigidBatching, materials::View};

fn placements(runtime: &mut Runtime, visual: Visual) -> Result<Vec<DrawInstance>> {
    (0..40)
        .map(|index| {
            let t = index as f32 * 0.02;
            instance(
                runtime,
                visual,
                Mat4::from_scale_rotation_translation(
                    Vec3::new(1.0 + t, 1.2, 1.0),
                    Quat::from_rotation_y(0.3 + t),
                    Vec3::new(6.0 * index as f32, 1.5, 0.25),
                ),
            )
        })
        .collect()
}

#[test]
fn cube_batch_preserves_repeated_slots_transforms_and_hits() -> Result<()> {
    let project = project()?;
    let mut runtime = Runtime::default();
    let mut draws = placements(&mut runtime, Visual::Cube)?;
    let mut second = draws[3].transform;
    second.w_axis.x = 280.0;
    draws.push(instance(&mut runtime, Visual::Cube, second)?);
    draws[5].transform = Mat4::from_scale_rotation_translation(
        Vec3::new(0.52, 1.55, 0.52),
        Quat::from_rotation_y(0.9),
        Vec3::new(30.0, 1.55, 0.0),
    );
    let pack = |reuse| AuthoredIndexed::new(&project, &[], &draws, true, reuse, |_| (None, None));
    let baseline = pack(GeometryReuse::Discard)?;
    let batch = pack(GeometryReuse::BatchRigid(RigidBatching::Adjacent))?;
    assert_eq!(batch.mesh.draw_group_ends(), [1]);
    assert_eq!(batch.mesh.material_vertex_count(), Some(24));
    assert_eq!(batch.instances.bases().len(), draws.len());
    assert!(batch.instances.basis(draws.len()).is_none());
    let [min, max] = batch.caster_bounds();
    let vertices = batch.mesh.material_vertices().unwrap();
    for ((draw, pick), old) in draws.iter().zip(&batch.picks).zip(&baseline.picks) {
        assert_eq!((pick.entity, pick.slot), (old.entity, old.slot));
        let instance = batch.instances.instance(pick.slot);
        let basis = batch.instances.basis(pick.slot).unwrap();
        let matrix = Mat3::from_mat4(draw.transform);
        assert_eq!(basis.columns(), matrix.to_cols_array_2d());
        for vertex in vertices {
            let point = Vec3::from_array(instance.world_position(vertex.position, Some(basis)));
            let target = draw
                .transform
                .transform_point3(Vec3::from_array(vertex.position));
            assert!(point.abs_diff_eq(target, 3e-5));
            assert!(point.cmpge(min).all() && point.cmple(max).all());
            let n = Vec3::from_slice(&vertex.normal_roughness);
            let expected = (matrix.inverse().transpose() * n).normalize();
            assert!(Vec3::from_array(basis.normal(n.to_array())).abs_diff_eq(expected, 2e-6));
        }
    }
    let camera = View {
        clip: Mat4::from_scale(Vec3::splat(0.1))
            * Mat4::from_translation(Vec3::Z * 5.0 - second.w_axis.truncate()),
        eye: Vec3::Z,
        view_depth: Vec4::Z,
        level_back: Vec3::Z,
        style: Default::default(),
        orthographic: true,
    };
    let mut hits = Vec::new();
    batch
        .visit_hits(
            camera,
            Extent {
                width: 100,
                height: 100,
            },
            [50.0; 2],
            |entity, _| hits.push(entity),
        )
        .unwrap();
    assert_eq!(hits, [draws.last().unwrap().entity]);
    Ok(())
}

#[test]
fn cube_batch_falls_back_for_motion_mirrors_and_interleaving() -> Result<()> {
    let mut project = project()?;
    project
        .meshes
        .push(triangle_mesh([Vec3::ZERO, Vec3::X, Vec3::Y])?);
    let mut runtime = Runtime::default();
    let mut draws = placements(&mut runtime, Visual::Cube)?;
    let moving = draws[20].entity;
    let pack = |draws: &[DrawInstance], mode, rotate, density| {
        let mut visited = std::collections::HashSet::new();
        AuthoredIndexed::with_skins(
            &project,
            &[],
            (draws, None, None),
            true,
            GeometryReuse::BatchRigid(mode),
            |id| {
                assert!(visited.insert(id));
                (None, (density && id == moving).then_some(20.0))
            },
            |id| rotate && id == moving,
        )
    };
    let ordered = RigidBatching::Adjacent;
    let rotating = pack(&draws, ordered, true, false)?;
    assert!(rotating.instances.bases().is_empty());
    assert!(rotating.picks[20].rigid_body.is_some());
    let density = pack(&draws, ordered, false, true)?;
    assert!(density.instances.bases().is_empty());
    assert!(density.instances.has_camera_distances());
    draws[4].transform *= Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    assert!(
        pack(&draws, ordered, false, false)?
            .instances
            .bases()
            .is_empty()
    );
    draws[4].transform *= Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    draws.insert(10, instance(&mut runtime, Visual::Mesh(0), Mat4::IDENTITY)?);
    assert!(
        pack(&draws, ordered, false, false)?
            .instances
            .bases()
            .is_empty()
    );
    let reordered = pack(&draws, RigidBatching::Reorder, false, false)?;
    assert_eq!(reordered.mesh.draw_group_ends().len(), 2);
    assert!(
        reordered
            .instances
            .basis(reordered.picks[10].slot)
            .is_none()
    );
    assert_eq!(reordered.instances.bases().len(), draws.len() - 1);
    Ok(())
}

#[test]
fn rigid_batch_reconstructs_both_coordinate_modes_and_picks_the_transformed_mesh() -> Result<()> {
    let mut project = project()?;
    let points = [
        Vec3::new(0.5, 0.5, 1.0),
        Vec3::new(2.0, 0.5, 1.0),
        Vec3::new(0.5, 1.5, 1.0),
    ];
    let mesh = triangle_mesh(points)?;
    let (source_center, scale) = mesh_normalization(&mesh);
    project.meshes.push(mesh);
    let mut runtime = Runtime::default();
    let draws = placements(&mut runtime, Visual::Mesh(0))?;
    for source in [false, true] {
        let batch = AuthoredIndexed::new(
            &project,
            &[],
            &draws,
            source,
            GeometryReuse::BatchRigid(RigidBatching::Adjacent),
            |_| (None, None),
        )?;
        assert_eq!(batch.mesh.draw_group_ends(), [1]);
        assert_eq!(batch.mesh.material_vertex_count(), Some(3));
        assert_eq!(batch.instances.bases().len(), draws.len() - 1);
        let vertices = batch.mesh.material_vertices().unwrap();
        let indices = batch.mesh.wide_indices().unwrap();
        let [min, max] = batch.caster_bounds();
        let local = |point| {
            if source {
                point
            } else {
                (point - source_center) * scale
            }
        };
        for (draw, pick) in draws.iter().zip(&batch.picks) {
            assert_eq!(draw.entity, pick.entity);
            let instance = batch.instances.instance(pick.slot);
            let basis = batch.instances.basis(pick.slot);
            let [x, y, z, half] = instance.center_half_size;
            let center = Vec3::new(x, y, z);
            assert!((center - Vec3::splat(half)).cmpge(min).all());
            assert!((center + Vec3::splat(half)).cmple(max).all());
            let normal =
                (Mat3::from_mat4(draw.transform).inverse().transpose() * Vec3::Z).normalize();
            for (&index, point) in indices[pick.indices.clone()].iter().zip(points) {
                let vertex = vertices[index as usize];
                let world = Vec3::from_array(instance.world_position(vertex.position, basis));
                assert!(world.abs_diff_eq(draw.transform.transform_point3(local(point)), 3e-5));
                assert!((world - center).abs().max_element() <= half + 2e-5);
                let n = Vec3::from_slice(&vertex.normal_roughness);
                let n = basis.map_or(n, |b| Vec3::from_array(b.normal(n.to_array())));
                assert!(n.abs_diff_eq(normal, 2e-6));
            }
        }
        let target = &draws[27];
        let focus = target
            .transform
            .transform_point3(local(points.into_iter().sum::<Vec3>() / 3.0));
        let camera = View {
            clip: Mat4::from_translation(Vec3::Z * 0.75 - focus),
            eye: Vec3::Z,
            view_depth: Vec4::Z,
            level_back: Vec3::Z,
            style: Default::default(),
            orthographic: true,
        };
        let mut hits = Vec::new();
        batch
            .visit_hits(
                camera,
                Extent {
                    width: 100,
                    height: 100,
                },
                [50.0; 2],
                |entity, _| hits.push(entity),
            )
            .unwrap();
        assert_eq!(hits, [target.entity]);
    }
    Ok(())
}

#[test]
fn rigid_batch_preserves_interleaved_slots_and_unbatchable_placements() -> Result<()> {
    let mut project = project()?;
    project
        .meshes
        .push(triangle_mesh([Vec3::ZERO, Vec3::X, Vec3::Y])?);
    let mut runtime = Runtime::default();
    let mut draws = placements(&mut runtime, Visual::Mesh(0))?;
    let mut material = SurfaceMaterial::constant(MeshMaterial::default());
    material.definition.alpha_mode = AlphaMode::Mask;
    let other = placements(
        &mut runtime,
        Visual::MaterialMesh {
            mesh: 0,
            material: 0,
        },
    )?;
    draws[1].transform = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    draws[2].transform = Mat4::from_scale(Vec3::new(0.001, 1.0, 1.0));
    let wind = draws[3].entity;
    let density = draws[4].entity;
    let rotating = draws[5].entity;
    let draws = draws
        .into_iter()
        .zip(other)
        .flat_map(|(a, b)| [a, b])
        .collect::<Vec<_>>();
    let mut batch = AuthoredIndexed::with_skins(
        &project,
        &[material],
        (&draws, None, None),
        true,
        GeometryReuse::BatchRigid(RigidBatching::Reorder),
        |id| {
            let sway = Sway::new(
                FoliageWind {
                    amplitude: Vec3::X,
                    frequency: 1.0,
                },
                "wind",
            );
            ((id == wind).then_some(sway), (id == density).then_some(5.0))
        },
        |id| id == rotating,
    )?;
    assert_eq!(batch.mesh.draw_group_ends().len(), 7);
    assert_eq!(batch.instances.bases().len(), draws.len() - 7);
    let rest = batch.instances.clone();
    let rotating_slot = batch.picks[10].slot;
    assert!(batch.picks[10].rigid_body.is_some());
    let expanded = batch.wind.with_runtime_slots(vec![rotating_slot])?;
    assert!(rest.same_bases(&expanded));
    batch.sample_wind(Duration::from_secs_f32(0.25))?;
    for (index, (draw, pick)) in draws.iter().zip(&batch.picks).enumerate() {
        assert_eq!(pick.entity, draw.entity);
        let basis = batch.instances.basis(pick.slot);
        assert_eq!(
            basis.is_some(),
            index >= 2 && (index % 2 == 1 || index > 10)
        );
        assert_eq!(basis, rest.basis(pick.slot));
        assert_eq!(
            rest.instance(pick.slot).center_half_size
                != batch.instances.instance(pick.slot).center_half_size,
            draw.entity == wind,
        );
    }
    Ok(())
}

#[test]
fn rigid_batch_adjacent_preserves_coplanar_order_and_repeated_transform_groups() -> Result<()> {
    let mut project = project()?;
    project
        .meshes
        .push(triangle_mesh([Vec3::ZERO, Vec3::X, Vec3::Y])?);
    let mut runtime = Runtime::default();
    let mut draws = placements(&mut runtime, Visual::Mesh(0))?;
    for (i, draw) in draws.iter_mut().enumerate() {
        draw.transform = Mat4::from_scale(Vec3::splat(1.0 + i as f32 * 0.01));
    }
    let other = instance(
        &mut runtime,
        Visual::MaterialMesh {
            mesh: 0,
            material: 0,
        },
        Mat4::IDENTITY,
    )?;
    let repeated = instance(&mut runtime, Visual::Mesh(0), draws[2].transform)?;
    draws.insert(5, other);
    draws.insert(9, repeated);
    let pack = |reuse| {
        AuthoredIndexed::new(
            &project,
            &[SurfaceMaterial::constant(MeshMaterial::default())],
            &draws,
            true,
            reuse,
            |_| (None, None),
        )
    };
    let baseline = pack(GeometryReuse::Discard)?;
    let adjacent = pack(GeometryReuse::BatchRigid(RigidBatching::Adjacent))?;
    let reorder = pack(GeometryReuse::BatchRigid(RigidBatching::Reorder))?;
    let order =
        |batch: &AuthoredIndexed| batch.picks.iter().map(|pick| pick.slot).collect::<Vec<_>>();
    assert_eq!(order(&adjacent), order(&baseline));
    assert_ne!(order(&reorder), order(&baseline));
    assert_eq!(adjacent.mesh.draw_group_ends().len(), 5);
    assert_eq!(reorder.mesh.draw_group_ends().len(), 2);
    assert_eq!(adjacent.picks[2].indices, adjacent.picks[9].indices);
    assert_ne!(adjacent.picks[2].indices, adjacent.picks[1].indices);
    assert_ne!(adjacent.picks[2].indices, adjacent.picks[3].indices);
    Ok(())
}

#[test]
fn rigid_batch_keeps_blended_groups_and_rejects_singular_transforms() -> Result<()> {
    let mut project = project()?;
    project
        .meshes
        .push(triangle_mesh([Vec3::ZERO, Vec3::X, Vec3::Y])?);
    let mut material = SurfaceMaterial::constant(MeshMaterial::default());
    material.definition.alpha_mode = AlphaMode::Blend;
    let mut draws = placements(
        &mut Runtime::default(),
        Visual::MaterialMesh {
            mesh: 0,
            material: 0,
        },
    )?;
    let pack = |draws: &[DrawInstance], material| {
        AuthoredIndexed::new(
            &project,
            &[material],
            draws,
            true,
            GeometryReuse::BatchRigid(RigidBatching::Reorder),
            |_| (None, None),
        )
    };
    let blend = pack(&draws, material.clone())?;
    assert_eq!(blend.mesh.draw_group_ends().len(), draws.len());
    assert!(blend.instances.bases().is_empty());
    material.definition.alpha_mode = AlphaMode::Opaque;
    draws[7].transform = Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0));
    let error = pack(&draws, material).err().unwrap();
    assert!(
        error
            .to_string()
            .contains("singular authored indexed transform")
    );
    Ok(())
}
