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
