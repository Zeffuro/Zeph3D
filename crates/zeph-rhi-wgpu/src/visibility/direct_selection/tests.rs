use anyhow::Result;
use zeph_rhi::VisibilityMesh;

use super::*;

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
