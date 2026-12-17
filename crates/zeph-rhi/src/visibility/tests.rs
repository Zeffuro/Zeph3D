use super::*;

#[test]
fn draw_group_lookup_preserves_boundaries_and_sentinels() -> Result<()> {
    let vertex = VisibilityMaterialVertex {
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let part = VisibilityMesh::new_textured(vec![vertex; 3], vec![0, 1, 2, 0, 2, 1])?;
    assert_eq!(part.draw_group(0), 0);
    assert_eq!(part.draw_group(usize::MAX), 0);
    assert_eq!(VisibilityMesh::empty_authored().draw_group(0), 0);

    let mesh = VisibilityMesh::new_grouped(vec![
        (part.clone(), vec![3, 3]),
        (part.clone(), vec![6]),
        (part, vec![3, 3]),
    ])?;
    for (draw, expected) in [0, 0, 1, 2, 2, 3].into_iter().enumerate() {
        assert_eq!(mesh.draw_group(draw), expected);
    }

    let mut groups = vec![vec![3]; MAX_AUTHORED_GROUPS];
    groups[0].resize(1 + MAX_AUTHORED_DRAW_COUNT - MAX_AUTHORED_GROUPS, 3);
    let wide = VisibilityMesh::new_authored(
        vec![vertex; 3],
        [0, 1, 2].repeat(MAX_AUTHORED_DRAW_COUNT),
        groups,
    )?;
    for draw in 0..=MAX_AUTHORED_DRAW_COUNT {
        let expected = wide
            .draw_group_ends()
            .partition_point(|&end| (end as usize) <= draw);
        assert_eq!(wide.draw_group(draw), expected);
    }
    assert_eq!(wide.draw_group(usize::MAX), MAX_AUTHORED_GROUPS);
    Ok(())
}

#[test]
fn inactive_authored_slots_preserve_camera_groups_and_motion_identity() -> Result<()> {
    let vertex = VisibilityMaterialVertex {
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let mesh =
        VisibilityMesh::new_authored(vec![vertex; 3], vec![0, 1, 2, 0, 1, 2], vec![vec![3]; 2])?;
    let center = |x| VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, 0.1],
        color: [1.0; 4],
    };
    let groups = vec![vec![center(0.0), center(0.2)], vec![center(0.4)]];
    let all =
        ResidentVisibilityInstances::new_partitioned_authored_groups(groups.clone(), [0, 1, 2])?;
    let mixed = ResidentVisibilityInstances::new_partitioned_authored_groups(groups, [0, 1])?;
    assert!(all.with_inactive_slots(&[1, 0]).is_err());
    assert!(all.with_inactive_slots(&[0, 0]).is_err());
    assert!(all.with_inactive_slots(&[3]).is_err());
    assert!(mixed.with_inactive_slots(&[2]).is_err());

    let hidden = mixed.with_inactive_slots(&[0, 1])?;
    assert!(!mixed.same_allocation(&hidden));
    assert!(mixed.same_motion_slots(&hidden));
    assert!(mixed.shares_static_poses(&hidden));
    assert!(hidden.same_allocation(&hidden.with_inactive_slots(&[0, 1])?));
    assert!(hidden.with_motion_partition([0, 2]).is_err());
    let mut poses = hidden.as_slice().to_vec();
    poses[0] = center(0.6);
    let moved = hidden.with_moved_instances(poses)?;
    assert!(moved.same_active_slots(&hidden));
    assert!(!moved.slot_active(0) && moved.slot_active(2));
    assert!(mixed.same_allocation(&hidden.with_inactive_slots(&[])?));

    let view = VisibilityView::new([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])?;
    let mut ids = Vec::new();
    let frame = VisibilityFrame::with_mesh(view, &mesh, &hidden);
    frame.validate()?;
    assert!(!frame.camera_contains(0) && frame.camera_contains(2));
    frame.select_camera(&mut ids);
    assert_eq!(ids, [2]);
    let ranges = hidden.group_ranges(Some(&ids)).unwrap();
    assert_eq!(ranges.range(0), 0..0);
    assert_eq!(ranges.range(1), 0..1);
    let none = all.with_inactive_slots(&[0, 1, 2])?;
    VisibilityFrame::with_mesh(view, &mesh, &none).select_camera(&mut ids);
    assert!(ids.is_empty());
    VisibilityFrame::with_mesh(view, &mesh, &all).select_camera(&mut ids);
    assert_eq!(ids, [0, 1, 2]);
    Ok(())
}

#[test]
fn authored_vertex_reuse_validates_new_vertices_and_seals_copies() -> Result<()> {
    let vertex = VisibilityMaterialVertex {
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let previous = VisibilityMesh::new_authored(vec![vertex; 3], vec![0, 1, 2], vec![vec![3]])?;
    let mut stream = AuthoredVertexStream::default();
    let mut invalid = vertex;
    invalid.uv[0] = f32::NAN;
    stream.push(invalid)?;
    assert!(stream.append_from_mesh(&previous, 0..2).is_err());
    assert_eq!(stream.len(), 1);
    stream.tail_mut(0)?[0] = vertex;
    assert!(stream.append_from_mesh(&previous, 1..4).is_err());
    stream.append_from_mesh(&previous, 0..2)?;
    assert!(stream.tail_mut(2).is_err());
    assert!(stream.tail_mut(3)?.is_empty());
    let rebuilt = VisibilityMesh::from_authored_stream(stream, vec![0, 2, 1], vec![vec![3]])?;
    assert_eq!(
        rebuilt.authored_vertex_copies(&previous),
        Some(
            &[AuthoredVertexCopy {
                source: 0..2,
                destination: 1
            }][..]
        )
    );
    assert_eq!(rebuilt.wide_indices(), Some(&[0, 2, 1][..]));
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(rebuilt.material_vertices().unwrap()),
        bytemuck::cast_slice::<_, u8>(previous.material_vertices().unwrap()),
    );

    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&previous, 0..2)?;
    stream.push(invalid)?;
    assert!(VisibilityMesh::from_authored_stream(stream, vec![0, 1, 2], vec![vec![3]]).is_err());
    Ok(())
}

#[test]
fn authored_vertices_share_backing_across_rebuilds_and_read_reordered_ranges() -> Result<()> {
    let vertex = |x| VisibilityMaterialVertex {
        position: [x, 0.0, 0.0],
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let original = VisibilityMesh::new_authored(
        [0.0, 0.1, 0.2, 0.3, 0.4, 0.5].map(vertex).to_vec(),
        vec![0, 1, 2, 3, 4, 5],
        vec![vec![3, 3]],
    )?;
    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&original, 0..2)?;
    stream.push(vertex(-0.2))?;
    stream.append_from_mesh(&original, 3..6)?;
    let changed =
        VisibilityMesh::from_authored_stream(stream, vec![0, 1, 2, 3, 4, 5], vec![vec![3, 3]])?;
    let original_vertices = original.material_vertices().unwrap();
    let mut chunk_bases = Vec::new();
    changed
        .visit_material_vertex_chunks(1..5, |start, chunk| {
            chunk_bases.push((start, chunk.len(), chunk.as_ptr()));
        })
        .unwrap();
    assert_eq!(chunk_bases.len(), 3);
    assert_eq!(chunk_bases[0], (1, 1, &original_vertices[1] as *const _));
    assert_eq!(chunk_bases[2], (3, 2, &original_vertices[3] as *const _));
    assert!(
        changed
            .visit_material_vertex_chunks(0..7, |_, _| {})
            .is_none()
    );

    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&changed, 1..5)?;
    stream.append_from_mesh(&changed, 0..1)?;
    let reordered = VisibilityMesh::from_authored_stream(stream, vec![0, 4, 3], vec![vec![3]])?;
    assert_eq!(
        reordered.authored_vertex_copies(&changed),
        Some(
            &[
                AuthoredVertexCopy {
                    source: 1..5,
                    destination: 0
                },
                AuthoredVertexCopy {
                    source: 0..1,
                    destination: 4
                },
            ][..]
        )
    );
    assert!(reordered.authored_vertex_copies(&original).is_none());
    drop(changed);
    let mut read = reordered.material_vertex_reader().unwrap();
    assert_eq!(
        [4, 1, 3, 0, 2].map(|index| read(index).position[0]),
        [0.0, -0.2, 0.4, 0.1, 0.3]
    );
    assert!(std::ptr::eq(read(0), &original_vertices[1]));
    assert_eq!(
        reordered
            .material_vertices()
            .unwrap()
            .iter()
            .map(|v| v.position[0])
            .collect::<Vec<_>>(),
        [0.1, -0.2, 0.3, 0.4, 0.0],
    );
    Ok(())
}

#[test]
fn authored_vertex_restore_keeps_the_current_mesh_as_upload_source() -> Result<()> {
    let vertex = VisibilityMaterialVertex {
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let mut moved = vertex;
    moved.position[0] = 0.5;
    let rest = VisibilityMesh::new_authored(vec![vertex; 3], vec![0, 1, 2], vec![vec![3]])?;
    let mut stream = AuthoredVertexStream::default();
    stream.push(moved)?;
    stream.append_from_mesh(&rest, 1..3)?;
    let current = rest.with_authored_vertices(stream)?;

    let mut stream = AuthoredVertexStream::default();
    stream.retain_upload_source(&current);
    stream.append_from_mesh(&rest, 0..1)?;
    stream.append_from_mesh(&current, 1..3)?;
    let restored = current.with_authored_vertices(stream)?;
    assert_eq!(
        restored.authored_vertex_copies(&current),
        Some(
            &[AuthoredVertexCopy {
                source: 1..3,
                destination: 1
            }][..]
        ),
    );
    assert!(restored.shares_material_vertex_span(&rest, 0..3));
    Ok(())
}

#[test]
fn authored_index_reuse_checks_new_vertex_bounds_and_draw_coverage() -> Result<()> {
    let vertex = VisibilityMaterialVertex {
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let previous = VisibilityMesh::new_authored(vec![vertex; 4], vec![0, 1, 2], vec![vec![3]])?;
    let vertices = |count| AuthoredVertexStream::from_vertices(vec![vertex; count]);
    let share = |count, draws| {
        VisibilityMesh::from_authored_stream_reusing_indices(vertices(count), &previous, draws)
    };
    let smaller = share(3, vec![vec![3]])?;
    assert!(std::ptr::eq(smaller.index_bytes(), previous.index_bytes()));
    assert!(share(2, vec![vec![3]]).is_err());
    assert!(share(4, vec![vec![6]]).is_err());
    Ok(())
}

#[test]
fn authored_vertices_release_large_backing_after_a_mesh_shrinks() -> Result<()> {
    let vertex = VisibilityMaterialVertex {
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let original = VisibilityMesh::new_authored(vec![vertex; 5000], vec![0, 1, 2], vec![vec![3]])?;
    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&original, 0..3)?;
    let small = VisibilityMesh::from_authored_stream(stream, vec![0, 1, 2], vec![vec![3]])?;
    assert_ne!(
        small.material_vertices().unwrap().as_ptr(),
        original.material_vertices().unwrap().as_ptr()
    );
    assert_eq!(small.material_vertex_count(), Some(3));
    assert_eq!(
        small.authored_vertex_copies(&original),
        Some(
            &[AuthoredVertexCopy {
                source: 0..3,
                destination: 0
            }][..]
        )
    );
    Ok(())
}

#[test]
fn cube_frustum_accepts_touching_bounds_and_rejects_all_six_outside_planes() -> Result<()> {
    let view = VisibilityView::new([
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ])?;
    let instance = |center_half_size| VisibilityInstance {
        center_half_size,
        color: [1.; 4],
    };
    for outside in [
        [-1.25, 0., 0.5, 0.125],
        [1.25, 0., 0.5, 0.125],
        [0., -1.25, 0.5, 0.125],
        [0., 1.25, 0.5, 0.125],
        [0., 0., -0.25, 0.125],
        [0., 0., 1.25, 0.125],
    ] {
        assert!(!view.contains(&instance(outside)));
        let [x, y, z, _] = outside;
        assert!(view.contains(&instance([x, y, z, 0.25])));
    }
    let instances = [
        instance([0., 0., 0.5, 0.125]),
        instance([2., 0., 0.5, 0.125]),
    ];
    let batch = VisibilityFrame::new(view, &instances);
    batch.validate()?;
    batch.with_cpu_draw([0.; 4], |frame| {
        assert_eq!(frame.vertices.len(), VISIBILITY_INDICES.len());
        frame.validate()
    })?;
    Ok(())
}
