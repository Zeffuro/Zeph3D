use anyhow::Result;
use zeph_rhi::VisibilityMesh;

use super::*;

#[test]
fn packed_patches_follow_reordered_visibility_and_camera_changes() -> Result<()> {
    let mesh = VisibilityMesh::new_authored(
        vec![
            zeph_rhi::VisibilityMaterialVertex {
                normal_roughness: [0., 0., 1., 1.5],
                ..Default::default()
            };
            3
        ],
        vec![0, 1, 2],
        vec![vec![3]],
    )?;
    let pose = |x| VisibilityInstance {
        center_half_size: [x, 0., 0.5, 0.1],
        color: [1.; 4],
    };
    let mut group = vec![pose(0.); 259];
    group[0] = pose(-1.);
    group[128] = pose(2.);
    let base = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![group],
        [1, 127, 128, 258],
    )?;
    let mut selection = DirectSelection::default();
    let mut slots = Vec::new();
    let mut packed = Vec::new();
    for (shift, first, middle, last, reuse) in [
        (0., 0., 2., 0., false),
        (0., 2., 0., 0., false),
        (0., 2., 0.3, 0.3, true),
        (-0.5, 2., 0.3, 0.3, false),
        (-0.5, 2., 0.5, 0.5, true),
        (-0.5, 0., 2., 2., false),
        (-0.5, 0.1, 2., 2., true),
    ] {
        let view = VisibilityView::new([
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [shift, 0., 0., 1.],
        ])?;
        let moved = base.with_pose_updates(&[
            (1, pose(first).center_half_size),
            (127, pose(last).center_half_size),
            (128, pose(middle).center_half_size),
            (258, pose(last).center_half_size),
        ])?;
        let frame = VisibilityFrame::with_mesh(view, &mesh, &moved);
        assert_eq!(selection.select(frame, &mut slots), reuse);
        let before = packed.clone();
        if reuse {
            let writes = selection.patch(frame, &slots, &mut packed);
            let changed: Vec<_> = (0..packed.len())
                .filter(|&i| before[i].center_half_size != packed[i].center_half_size)
                .collect();
            assert!(!changed.is_empty());
            assert_eq!(
                writes.iter().cloned().flatten().collect::<Vec<_>>(),
                changed
            );
        } else {
            packed = slots.iter().map(|&s| *frame.instance(s as usize)).collect();
        }
        let expected: Vec<_> = (0..259).filter(|&i| frame.camera_contains(i)).collect();
        assert!(
            slots
                .iter()
                .map(|&s| s as usize)
                .eq(expected.iter().copied())
        );
        for (&slot, actual) in expected.iter().zip(&packed) {
            assert_eq!(
                actual.center_half_size,
                frame.instance(slot).center_half_size
            );
        }
    }
    Ok(())
}

#[test]
fn direct_selection_reuses_static_slots_across_motion() -> Result<()> {
    let mesh = VisibilityMesh::new(
        vec![
            [0.0, 0.0, 0.0, 1.0],
            [0.1, 0.0, 0.0, 1.0],
            [0.0, 0.1, 0.0, 1.0],
        ],
        vec![0, 1, 2],
    )?;
    let clip = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let view = VisibilityView::with_eye(clip, [0.0, 0.0, 0.5, 1.0])?;
    let pose = |x| VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, 0.1],
        color: [1.0; 4],
    };
    let base = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(0.0), pose(0.2)], vec![pose(0.4), pose(2.0)]],
        [3, 2, 1],
    )?
    .with_camera_distances(vec![Some(0.5), None, None, None])?;
    let mut selection = DirectSelection::default();
    let mut slots = Vec::new();
    let frame = VisibilityFrame::with_mesh(view, &mesh, &base);
    assert!(!selection.select(frame, &mut slots));
    assert_eq!(slots, [0, 1, 2]);
    let mut packed: Vec<_> = slots
        .iter()
        .map(|&slot| *frame.instance(slot as usize))
        .collect();

    let inside = base.with_moved_instances(vec![pose(0.0), pose(0.3), pose(0.5), pose(3.0)])?;
    let frame = VisibilityFrame::with_mesh(view, &mesh, &inside);
    assert!(selection.select(frame, &mut slots));
    let changed = selection.patch(frame, &slots, &mut packed);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0], 1..3);
    assert_eq!(packed[1].center_half_size, pose(0.3).center_half_size);
    assert_eq!(packed[2].center_half_size, pose(0.5).center_half_size);
    assert!(selection.patch(frame, &slots, &mut packed).is_empty());

    let crossed = base.with_moved_instances(vec![pose(0.0), pose(2.0), pose(0.4), pose(0.2)])?;
    let frame = VisibilityFrame::with_mesh(view, &mesh, &crossed);
    assert!(!selection.select(frame, &mut slots));
    assert_eq!(slots, [0, 2, 3]);
    let groups = crossed.group_ranges(Some(&slots)).unwrap();
    assert_eq!(groups.range(0), 0..1);
    assert_eq!(groups.range(1), 1..3);

    let inactive = crossed.with_inactive_slots(&[2])?;
    let frame = VisibilityFrame::with_mesh(view, &mesh, &inactive);
    assert!(!selection.select(frame, &mut slots));
    assert_eq!(slots, [0, 3]);

    let changed_eye = VisibilityView::with_eye(clip, [0.8, 0.0, 0.5, 1.0])?;
    let frame = VisibilityFrame::with_mesh(changed_eye, &mesh, &inactive);
    assert!(!selection.select(frame, &mut slots));
    assert_eq!(slots, [3]);

    let replaced = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(0.0), pose(2.0)], vec![pose(0.4), pose(0.2)]],
        [0, 1, 3],
    )?;
    let frame = VisibilityFrame::with_mesh(view, &mesh, &replaced);
    assert!(!selection.select(frame, &mut slots));
    assert_eq!(slots, [0, 2, 3]);
    Ok(())
}
