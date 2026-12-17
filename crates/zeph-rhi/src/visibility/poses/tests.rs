use super::*;
use crate::{VisibilityFrame, VisibilityMesh, VisibilityView};

fn pose(x: f32) -> VisibilityInstance {
    VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, 0.05],
        color: [0.2, 0.4, 0.6, 1.0],
    }
}

fn resolved(snapshot: &ResidentVisibilityInstances) -> Option<&[VisibilityInstance]> {
    match snapshot.values.as_ref() {
        InstanceValues::Sparse(poses) => poses.resolved.get().map(Box::as_ref),
        _ => None,
    }
}

#[test]
fn large_pose_copies_preserve_partial_blocks_and_boundary_edits() -> Result<()> {
    for len in [32767, 32768, 32769, 65535, 65536] {
        let mut expected = (0..len).map(|i| pose(i as f32)).collect::<Vec<_>>();
        let base =
            ResidentVisibilityInstances::new(expected.clone())?.with_motion_partition(0..len)?;
        let edits = [0, 1023, 1024, len - 1].map(|slot| {
            let bounds = pose(-(slot as f32)).center_half_size;
            expected[slot].center_half_size = bounds;
            (slot, bounds)
        });
        let changed = base.with_pose_updates(&edits)?;
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(changed.as_slice()),
            bytemuck::cast_slice::<_, u8>(&expected)
        );
        assert_eq!(base.instance(len - 1).center_half_size[0], (len - 1) as f32);
    }
    Ok(())
}

#[test]
fn scattered_pose_resolution_preserves_packed_bytes_and_sibling_snapshots() -> Result<()> {
    let mut original = (0..4096)
        .map(|slot| VisibilityInstance {
            color: [slot as f32 / 4096.0, 0.25, 0.75, 1.0],
            ..pose(slot as f32)
        })
        .collect::<Vec<_>>();
    let base =
        ResidentVisibilityInstances::new(original.clone())?.with_motion_partition(0..4096)?;
    let edits = (0..1024)
        .map(|i| (i * 4095 / 1023, pose(-(i as f32)).center_half_size))
        .collect::<Vec<_>>();
    let changed = base.with_pose_updates(&edits)?;
    let reverted = changed.with_pose_updates(&[
        (0, original[0].center_half_size),
        (4095, original[4095].center_half_size),
    ])?;
    assert!(resolved(&changed).is_none() && resolved(&reverted).is_none());
    for &(slot, bounds) in &edits[1..1023] {
        original[slot].center_half_size = bounds;
    }
    let assert_bytes = |snapshot: &ResidentVisibilityInstances, expected: &[VisibilityInstance]| {
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(snapshot.as_slice()),
            bytemuck::cast_slice::<_, u8>(expected)
        );
        assert!(std::ptr::eq(
            snapshot.as_slice(),
            resolved(snapshot).unwrap()
        ));
    };
    assert_bytes(&reverted, &original);
    assert!(resolved(&changed).is_none());
    original[0].center_half_size = edits[0].1;
    original[4095].center_half_size = edits[1023].1;
    assert_bytes(&changed, &original);
    assert_eq!(base.instance(0).center_half_size[0].to_bits(), 0);
    assert_eq!(base.instance(4095).center_half_size[0], 4095.0);
    Ok(())
}

#[test]
fn pose_patch_restores_siblings_without_resolving_whole_snapshots() -> Result<()> {
    let base =
        ResidentVisibilityInstances::new(vec![pose(0.0); 4096])?.with_motion_partition(0..4096)?;
    let left = base.with_pose_updates(&[
        (4089, pose(-0.0).center_half_size),
        (4093, pose(1.0).center_half_size),
    ])?;
    let right = base.with_pose_updates(&[(4095, pose(2.0).center_half_size)])?;
    let retained = left.with_pose_updates(&[(4093, pose(0.0).center_half_size)])?;
    for (from, to, expected) in [
        (&base, &left, 4089..4094),
        (&left, &right, 4089..4096),
        (&right, &left, 4089..4096),
        (&left, &retained, 4089..4094),
        (&retained, &base, 4089..4090),
        (&right, &base, 4095..4096),
    ] {
        let (offset, records) = to.pose_patch_from(from).unwrap();
        assert_eq!(offset..offset + records.len(), expected);
        let mut buffer = from.iter().copied().collect::<Vec<_>>();
        for (slot, &record) in expected.zip(records) {
            buffer[slot] = record;
        }
        for (slot, actual) in buffer.iter().enumerate() {
            assert!(same_bounds(actual, to.instance(slot)));
            assert_eq!(actual.color, to.instance(slot).color);
        }
        assert!(resolved(from).is_none() && resolved(to).is_none());
    }
    Ok(())
}

#[test]
fn pose_patch_requires_shared_storage_even_after_dense_rebase() -> Result<()> {
    let base =
        ResidentVisibilityInstances::new(vec![pose(0.0); 4096])?.with_motion_partition(0..4096)?;
    let edits = (0..1025)
        .map(|slot| (slot, pose(2.0).center_half_size))
        .collect::<Vec<_>>();
    let sparse = base.with_pose_updates(&edits[..1024])?;
    let dense = base.with_pose_updates(&edits)?;
    let next = dense.with_pose_updates(&[(4095, pose(1.0).center_half_size)])?;
    let unrelated = ResidentVisibilityInstances::new(base.as_slice().to_vec())?;
    assert!(sparse.pose_patch_from(&unrelated).is_none());
    assert!(next.pose_patch_from(&sparse).is_none());
    assert!(sparse.pose_patch_from(&dense).is_none());
    assert!(dense.pose_patch_from(&base).is_none());
    assert_eq!(next.pose_patch_from(&dense).unwrap().0, 4095);
    assert_eq!(sparse.pose_patch_from(&base).unwrap().1.len(), 1024);
    assert!(resolved(&sparse).is_none() && resolved(&next).is_none());
    Ok(())
}

#[test]
fn sparse_index_tracks_reverted_and_retained_slots_without_resolving() -> Result<()> {
    let start = ResidentVisibilityInstances::new(vec![pose(0.0); 4096])?
        .with_motion_partition((0..4096).step_by(4))?;
    let edits = |count, x| {
        (0..4096)
            .step_by(4)
            .take(count)
            .map(|slot| (slot, pose(x).center_half_size))
            .collect::<Vec<_>>()
    };
    let indexed = start.with_rest_pose_updates(&edits(1024, 3.0))?;
    let InstanceValues::Sparse(snapshot) = indexed.values.as_ref() else {
        panic!()
    };
    assert_eq!(snapshot.indices.len(), 4096);
    let retained = indexed.with_pose_updates(&edits(512, 0.0))?;
    let few = retained.with_rest_pose_updates(&edits(1023, 0.0))?;
    let InstanceValues::Sparse(last) = few.values.as_ref() else {
        panic!()
    };
    assert!(last.indices.is_empty());
    for (view, first) in [(&indexed, 0), (&retained, 2048), (&few, 4092)] {
        for (slot, actual) in view.iter().enumerate() {
            let x = if slot >= first && slot % 4 == 0 {
                3.0
            } else {
                0.0
            };
            assert_eq!(
                view.instance(slot).center_half_size,
                pose(x).center_half_size
            );
            assert_eq!(actual.center_half_size, pose(x).center_half_size);
        }
        assert!(resolved(view).is_none());
    }
    let mut invalid = edits(1024, 1.0);
    invalid.last_mut().unwrap().1[0] = f32::NAN;
    assert!(indexed.with_rest_pose_updates(&invalid).is_err());
    assert_eq!(
        indexed.instance(0).center_half_size,
        pose(3.0).center_half_size
    );
    assert!(
        few.with_rest_pose_updates(&edits(1024, 0.0))?
            .same_allocation(&start)
    );
    Ok(())
}

#[test]
fn sparse_pose_updates_preserve_ancestry_and_snapshots() -> Result<()> {
    let start = ResidentVisibilityInstances::new(vec![pose(3.0); 4097])?
        .with_motion_partition([4096, 1])?;
    assert_eq!(start.motion_partition().unwrap().moving_slots(), [1, 4096]);
    let first = start.with_rest_pose_updates(&[
        (1, pose(0.0).center_half_size),
        (4096, pose(0.5).center_half_size),
    ])?;
    let held = first.with_rest_pose_updates(&[(1, pose(0.0).center_half_size)])?;
    assert!(held.same_allocation(&first));
    let second = held.with_rest_pose_updates(&[(1, pose(3.0).center_half_size)])?;
    assert!(!first.same_allocation(&second));
    assert!(first.shares_static_poses(&second));
    assert!(first.same_motion_layout(&second));
    assert_eq!(
        second.instance(1).center_half_size,
        pose(3.0).center_half_size
    );
    assert_eq!(
        second.instance(4096).center_half_size,
        pose(0.5).center_half_size
    );
    assert_eq!(
        first.instance(1).center_half_size,
        pose(0.0).center_half_size
    );
    assert_eq!(second.iter().count(), 4097);
    assert!(resolved(&first).is_none());
    assert!(resolved(&second).is_none());
    let returned = second.with_rest_pose_updates(&[(4096, pose(3.0).center_half_size)])?;
    assert!(returned.same_allocation(&start));
    assert_eq!(
        first.as_slice()[1].center_half_size,
        pose(0.0).center_half_size
    );
    assert_eq!(
        second.as_slice()[1].center_half_size,
        pose(3.0).center_half_size
    );
    assert_eq!(first.as_slice()[1].color, start.as_slice()[1].color);
    Ok(())
}

#[test]
fn sparse_pose_updates_keep_wind_and_rest_density_independent() -> Result<()> {
    let mut start = ResidentVisibilityInstances::new(vec![pose(0.0); 64])?
        .with_motion_partition([1, 9])?
        .with_camera_distances((0..64).map(|slot| (slot == 1).then_some(1.0)).collect())?;
    let eye = [0.0, 0.0, 0.0, 1.0];
    assert!(start.camera_distance_visible(1, &eye));
    start.set_camera_distance_filter(false);
    let shifted = start.with_rest_pose_updates(&[(1, pose(3.0).center_half_size)])?;
    let mut wind = shifted
        .with_pose_updates(&[(1, pose(0.2).center_half_size)])?
        .with_inactive_slots(&[9])?;
    assert!(wind.set_camera_distance_filter(true));
    assert!(!wind.camera_distance_visible(1, &eye));
    assert!(!wind.slot_active(9));
    assert_eq!(
        wind.instance(1).center_half_size,
        pose(0.2).center_half_size
    );
    let mut revealed = wind.with_rest_pose_updates(&[(1, pose(0.2).center_half_size)])?;
    assert!(revealed.camera_distance_visible(1, &eye));
    assert!(!revealed.same_allocation(&wind));
    revealed = revealed.with_inactive_slots(&[])?;
    assert!(revealed.slot_active(9));
    assert!(wind.shares_static_poses(&revealed));
    assert!(resolved(&wind).is_none());
    Ok(())
}

#[test]
fn sparse_camera_selection_matches_dense_and_does_not_resolve_on_read() -> Result<()> {
    let start =
        ResidentVisibilityInstances::new(vec![pose(3.0); 24])?.with_motion_partition([6, 8, 21])?;
    let moved = start
        .with_rest_pose_updates(&[
            (6, pose(0.5).center_half_size),
            (21, pose(0.0).center_half_size),
        ])?
        .with_inactive_slots(&[6])?;
    let mesh = VisibilityMesh::new(
        vec![
            [-0.5, -0.5, 0.5, 1.0],
            [0.5, -0.5, 0.5, 1.0],
            [0.0, 0.5, 0.5, 1.0],
        ],
        vec![0, 1, 2],
    )?;
    let view = VisibilityView::new([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])?;
    let frame = VisibilityFrame::with_mesh(view, &mesh, &moved);
    let mut sparse = Vec::new();
    frame.select_camera(&mut sparse);
    assert_eq!(sparse, [21]);
    assert!(frame.camera_contains(21));
    assert!(!frame.camera_contains(6));
    assert!(resolved(&moved).is_none());
    let dense = moved.with_moved_instances(moved.as_slice().to_vec())?;
    let mut comparison = Vec::new();
    VisibilityFrame::with_mesh(view, &mesh, &dense).select_camera(&mut comparison);
    assert_eq!(sparse, comparison);
    Ok(())
}

fn check_sparse_selection(
    poses: &ResidentVisibilityInstances,
    hidden: &[bool],
) -> Result<Vec<u32>> {
    let vertex = crate::VisibilityMaterialVertex {
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let mesh = VisibilityMesh::new_authored(vec![vertex; 3], vec![0, 1, 2], vec![vec![3]])?;
    let view = VisibilityView::with_eye(
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.1, 0.0],
        ],
        [0.0, 0.0, 0.0, 1.0],
    )?;
    let frame = VisibilityFrame::with_mesh(view, &mesh, poses).with_camera_occlusion(hidden);
    frame.validate()?;
    assert_eq!(frame.camera_occlusion(), hidden);
    assert!(matches!(poses.values.as_ref(), InstanceValues::Sparse(_)));
    let expected: Vec<_> = (0..frame.instance_count())
        .filter(|&slot| frame.camera_contains(slot))
        .map(|slot| slot as u32)
        .collect();
    let mut ids = vec![u32::MAX];
    frame.select_camera(&mut ids);
    assert_eq!(ids, expected);
    assert!(resolved(poses).is_none());
    Ok(ids)
}

#[test]
fn sparse_camera_keeps_order_across_untouched_blocks_and_partial_tails() -> Result<()> {
    let touching = [0.75_f32, 0.0, 0.5, 0.125];
    let beyond = [0.75_f32.next_up(), 0.0, 0.5, 0.125];
    for len in (4095..=4105).chain([4159, 4160, 4161, 4223]) {
        let base = (0..len)
            .map(|slot| pose(if slot % 3 == 0 { 3.0 } else { 0.0 }))
            .collect();
        let start =
            ResidentVisibilityInstances::new_partitioned_authored_groups(vec![base], 0..len)?;
        let isolated = start.with_pose_updates(&[(2047, beyond)])?;
        let ids = check_sparse_selection(&isolated, &[])?;
        assert!(!ids.contains(&2047));
        let moved = isolated.with_pose_updates(&[
            (0, touching),
            (127, beyond),
            (128, touching),
            (255, touching),
            (2048, beyond),
            (len - 1, touching),
        ])?;
        let ids = check_sparse_selection(&moved, &[])?;
        assert_eq!(ids[0], 0);
        assert!(!ids.contains(&127));
        assert!(ids.contains(&128));
        assert_eq!(ids.last(), Some(&((len - 1) as u32)));
    }
    Ok(())
}

#[test]
fn sparse_camera_combines_rest_distance_inactivity_and_authored_occlusion() -> Result<()> {
    let len = 4099;
    let mut distances = vec![None; len];
    distances[127] = Some(0.5);
    distances[128] = Some(0.5_f32.next_down());
    distances[2048] = Some(0.5_f32.next_down());
    let start = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(0.0); len]],
        0..len,
    )?
    .with_camera_distances(distances)?;
    let mut moved = start
        .with_pose_updates(&[
            (127, pose(0.3).center_half_size),
            (128, pose(0.3).center_half_size),
            (4098, pose(0.3).center_half_size),
        ])?
        .with_inactive_slots(&[256, 4098])?;
    let mut hidden = vec![false; len];
    hidden[255] = true;
    hidden[4097] = true;
    let active = check_sparse_selection(&moved, &hidden)?;
    assert!(active.contains(&127));
    assert_eq!(active.len(), len - 6);
    assert!(moved.set_camera_distance_filter(false));
    let disabled = check_sparse_selection(&moved, &hidden)?;
    assert_eq!(disabled.len(), len - 4);
    let mut anchored = moved.with_rest_pose_updates(&[(127, pose(0.3).center_half_size)])?;
    assert!(anchored.set_camera_distance_filter(true));
    let updated = check_sparse_selection(&anchored, &hidden)?;
    assert!(!updated.contains(&127));
    assert_eq!(updated.len(), len - 7);
    Ok(())
}

#[test]
fn sparse_camera_reads_the_rebased_snapshot_after_partial_reverts() -> Result<()> {
    let start = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(3.0); 4096]],
        0..4096,
    )?;
    let edits = |step, x| {
        (0..4096)
            .step_by(step)
            .map(|slot| (slot, pose(x).center_half_size))
            .collect::<Vec<_>>()
    };
    let dense = start.with_rest_pose_updates(&edits(2, 0.0))?;
    assert!(matches!(dense.values.as_ref(), InstanceValues::Dense(_)));
    let moved = dense.with_rest_pose_updates(&edits(8, 3.0))?;
    let reverted = moved.with_rest_pose_updates(&edits(16, 0.0))?;
    for (snapshot, count) in [(&moved, 1536), (&reverted, 1792)] {
        let ids = check_sparse_selection(snapshot, &[])?;
        assert_eq!(ids.len(), count);
    }
    Ok(())
}

#[test]
fn sparse_pose_updates_validate_edits_and_rebase_dense_transitions() -> Result<()> {
    let start =
        ResidentVisibilityInstances::new(vec![pose(3.0); 16])?.with_motion_partition(0..10)?;
    let bounds = pose(0.0).center_half_size;
    for rejected in [
        vec![(3, bounds), (3, bounds)],
        vec![(4, bounds), (3, bounds)],
        vec![(10, bounds)],
        vec![(16, bounds)],
        vec![(1, [f32::NAN, 0.0, 0.5, 0.05])],
        vec![(1, [0.0, 0.0, 0.5, -0.05])],
    ] {
        assert!(start.with_pose_updates(&rejected).is_err());
    }
    let dense =
        start.with_rest_pose_updates(&(0..6).map(|slot| (slot, bounds)).collect::<Vec<_>>())?;
    assert!(matches!(dense.values.as_ref(), InstanceValues::Dense(_)));
    let sparse = dense.with_rest_pose_updates(&[(7, bounds)])?;
    assert!(matches!(sparse.values.as_ref(), InstanceValues::Sparse(_)));
    assert_eq!(sparse.instance(0).center_half_size, bounds);
    assert_eq!(sparse.instance(7).center_half_size, bounds);
    assert_eq!(
        sparse.instance(8).center_half_size,
        pose(3.0).center_half_size
    );
    assert!(start.shares_static_poses(&sparse));
    Ok(())
}

#[test]
fn dense_pose_updates_promote_only_after_enough_records_change() -> Result<()> {
    let original = pose(0.0);
    let start =
        ResidentVisibilityInstances::new(vec![original; 16])?.with_motion_partition(0..10)?;
    let updates = |changed| {
        (0..10)
            .map(|slot| {
                let center = if slot >= changed {
                    0.0
                } else if slot == 0 {
                    -0.0
                } else {
                    1.0
                };
                (slot, pose(center).center_half_size)
            })
            .collect::<Vec<_>>()
    };

    let held = start.with_pose_updates(&updates(0))?;
    assert!(start.same_allocation(&held));
    let sparse = start.with_pose_updates(&updates(5))?;
    assert!(matches!(sparse.values.as_ref(), InstanceValues::Sparse(_)));
    assert_eq!(
        sparse.instance(0).center_half_size[0].to_bits(),
        (-0.0_f32).to_bits()
    );
    let updated = updates(6);
    let dense = start.with_pose_updates(&updated)?;
    assert!(matches!(dense.values.as_ref(), InstanceValues::Dense(_)));
    assert!(start.shares_static_poses(&dense));
    let reference = start
        .clone()
        .with_camera_distances(vec![Some(1.0); 16])?
        .with_rest_pose_updates(&updated)?;
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(dense.as_slice()),
        bytemuck::cast_slice::<_, u8>(reference.as_slice())
    );

    let mut invalid = updated;
    invalid[9].1[3] = f32::NAN;
    let error = start.with_pose_updates(&invalid).unwrap_err();
    assert_eq!(error.to_string(), "invalid visibility bounds");
    assert!(start.iter().all(|record| same_bounds(record, &original)));
    Ok(())
}

#[test]
fn dense_rest_updates_keep_disabled_distance_anchors_current() -> Result<()> {
    let mut start = ResidentVisibilityInstances::new(vec![pose(0.0); 32])?
        .with_motion_partition(0..32)?
        .with_camera_distances(vec![Some(1.0); 32])?;
    let eye = [0.0, 0.0, 0.0, 1.0];
    assert!(start.set_camera_distance_filter(false));
    let moved = (0..32)
        .map(|slot| (slot, pose(4.0).center_half_size))
        .collect::<Vec<_>>();
    let mut wind = start.with_pose_updates(&moved)?;
    let mut anchored = wind.with_rest_pose_updates(&moved)?;
    let mut shifted = start.with_rest_pose_updates(&moved)?;
    assert!(shifted.set_camera_distance_filter(true));
    assert!(anchored.set_camera_distance_filter(true));
    assert!(wind.set_camera_distance_filter(true));
    for slot in 0..32 {
        assert!(wind.camera_distance_visible(slot, &eye));
        assert!(!anchored.camera_distance_visible(slot, &eye));
        assert!(!shifted.camera_distance_visible(slot, &eye));
    }
    Ok(())
}

#[test]
fn dense_rest_updates_validate_the_tail_and_keep_snapshots_independent() -> Result<()> {
    use crate::{VisibilityBasis, VisibilityBasisUpdate};

    let start = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(0.0); 32]],
        0..31,
    )?
    .with_inactive_slots(&[29])?;
    let basis =
        VisibilityBasis::from_columns([[0.05, 0.0, 0.0], [0.0, 0.05, 0.0], [0.0, 0.0, 0.05]])?;
    let start = start.with_rest_basis_updates(&[VisibilityBasisUpdate {
        slot: 30,
        bounds: pose(0.0).center_half_size,
        basis: Some(basis),
    }])?;
    let mut edits = (0..31)
        .map(|slot| (slot, pose(slot as f32 + 1.0).center_half_size))
        .collect::<Vec<_>>();
    let moved = start.with_rest_pose_updates(&edits)?;
    assert!(!moved.slot_active(29));
    assert!(moved.same_bases(&start));
    assert!(moved.same_allocation(&moved.with_rest_pose_updates(&edits)?));
    assert!(moved.shares_static_poses(&start));
    for (slot, instance) in moved.iter().enumerate() {
        let expected = edits.get(slot).map_or(pose(0.0).center_half_size, |e| e.1);
        assert_eq!(instance.center_half_size, expected);
        assert_eq!(instance.color, start.instance(slot).color);
    }
    edits[30].1[3] = 0.01;
    assert!(start.with_rest_pose_updates(&edits).is_err());
    edits.pop();
    edits[29].1[0] = f32::INFINITY;
    assert!(start.with_rest_pose_updates(&edits).is_err());
    assert!(start.iter().all(|v| same_bounds(v, &pose(0.0))));
    Ok(())
}
