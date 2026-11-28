use super::*;
use crate::VisibilityTranslationSource;

#[test]
fn static_pose_proof_rejects_bad_slots_and_full_batch_translation() -> Result<()> {
    let plant = VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.5, 0.1],
        color: [1.0; 4],
    };
    let groups = vec![vec![plant], vec![plant]];
    for slots in [vec![], vec![0, 0], vec![2]] {
        assert!(
            ResidentVisibilityInstances::new_partitioned_authored_groups(groups.clone(), slots)
                .is_err()
        );
    }
    let base = ResidentVisibilityInstances::new_partitioned_authored_groups(groups, [1])?;
    let mut poses = base.as_slice().to_vec();
    poses[1].center_half_size[0] = 0.25;
    let moved = base.with_moved_instances(poses.clone())?;
    assert!(base.shares_static_poses(&moved));
    poses[0].center_half_size[1] = -0.0;
    assert!(base.with_moved_instances(poses).is_err());
    let translated =
        VisibilityTranslationSource::new(&base, [false, true])?.translated([1.0, 0.0, 0.0])?;
    assert!(base.same_motion_slots(&translated));
    let dense = translated.with_moved_instances(translated.as_slice().to_vec())?;
    assert!(!base.shares_static_poses(&translated));
    assert!(!base.shares_static_poses(&dense));
    Ok(())
}

#[test]
fn replacing_rest_bounds_keeps_group_order_and_refreshes_the_static_proof() -> Result<()> {
    let plant = VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.5, 0.1],
        color: [1.0; 4],
    };
    let base = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![plant], vec![plant]],
        [1],
    )?
    .with_camera_distances(vec![Some(1.0), None])?;
    let new_bounds = [2.0, 0.0, 0.5, 0.2];
    let changed = base.with_rest_bounds(0, new_bounds)?;
    assert_eq!(changed.group_ends(), [1, 2]);
    assert!(!changed.shares_static_poses(&base));
    assert!(!changed.motion_partition().unwrap().is_moving(0));
    assert!(changed.motion_partition().unwrap().is_moving(1));
    let original_eye = [0.0, 0.0, 0.5, 1.0];
    assert!(base.camera_distance_visible(0, &original_eye));
    assert!(!changed.camera_distance_visible(0, &original_eye));
    assert!(changed.camera_distance_visible(0, &[2.0, 0.0, 0.5, 1.0]));
    assert!(
        base.with_rest_bounds(1, new_bounds)?
            .shares_static_poses(&base)
    );
    assert_eq!(base.as_slice()[0].center_half_size, plant.center_half_size);
    assert!(base.with_rest_bounds(2, new_bounds).is_err());
    Ok(())
}
