use super::*;
use crate::VisibilityInstance;

#[test]
fn basis_bounds_cover_rounded_corner_offsets() -> Result<()> {
    let u = f32::EPSILON;
    let basis = VisibilityBasis::from_columns([
        [1.0 + u, 0.0, 0.0],
        [0.5 * u, 1.0, 0.0],
        [1.5 * u, 0.0, 1.0],
    ])?;
    let x = basis.offset([1.0; 3])[0];
    assert_eq!(x, 1.0 + 4.0 * u);
    assert!(x <= basis.half_extent());
    Ok(())
}

fn pose(x: f32, half: f32) -> VisibilityInstance {
    VisibilityInstance {
        center_half_size: [x, 0.0, 0.0, half],
        color: [1.0; 4],
    }
}

#[test]
fn shared_basis_replaces_only_the_named_resident_slot() -> Result<()> {
    let rest = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(0.0, 1.0), pose(3.0, 1.0), pose(6.0, 1.0)]],
        [0],
    )?;
    let basis =
        VisibilityBasis::from_columns([[0.0, 2.0, 0.0], [-1.0, 0.5, 0.0], [0.0, 0.0, 0.5]])?;
    assert_eq!(basis.half_extent(), 2.5);
    assert_eq!(basis.vertex_columns()[1][3], 2.0);
    assert_eq!(basis.offset([1.0, -1.0, 1.0]), [1.0, 1.5, 0.5]);
    let change = VisibilityBasisUpdate {
        slot: 0,
        bounds: [0.25, 0.0, 0.0, 2.5],
        basis: Some(basis),
    };
    let next = rest.with_rest_basis_updates(&[change])?;
    assert_eq!(next.group_ends(), &[3]);
    assert_eq!(next.basis(0), Some(&basis));
    assert_eq!(next.basis(1), None);
    assert_eq!(
        next.instance(1).center_half_size,
        rest.instance(1).center_half_size
    );
    assert!(rest.bases().is_empty());
    assert!(next.shares_static_poses(&rest));
    assert!(!next.same_allocation(&rest));
    assert!(next.same_allocation(&next.with_rest_basis_updates(&[change])?));

    let reverse =
        VisibilityBasis::from_columns([[0.0, -2.0, 0.0], [1.0, -0.5, 0.0], [0.0, 0.0, 0.5]])?;
    let rotated = next.with_rest_basis_updates(&[VisibilityBasisUpdate {
        basis: Some(reverse),
        ..change
    }])?;
    assert_ne!(next.basis(0), rotated.basis(0));
    assert_eq!(
        next.instance(0).center_half_size,
        rotated.instance(0).center_half_size
    );
    assert!(!next.same_allocation(&rotated));
    let released = rotated.with_rest_basis_updates(&[VisibilityBasisUpdate {
        bounds: rest.instance(0).center_half_size,
        basis: None,
        ..change
    }])?;
    assert!(released.same_allocation(&rest));
    assert_eq!(rotated.basis(0), Some(&reverse));
    Ok(())
}

#[test]
fn shared_basis_rejects_bounds_winding_and_slot_mismatch() -> Result<()> {
    assert!(VisibilityBasis::from_columns([[1.0, 0.0, 0.0]; 3]).is_err());
    assert!(
        VisibilityBasis::from_columns([[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
            .is_err()
    );
    assert!(
        VisibilityBasis::from_columns([[f32::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
            .is_err()
    );
    let rest = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(0.0, 1.0), pose(3.0, 1.0)]],
        [0],
    )?;
    let basis = VisibilityBasis::from_columns([[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])?;
    let update = VisibilityBasisUpdate {
        slot: 0,
        bounds: [0.0, 0.0, 0.0, 2.0],
        basis: Some(basis),
    };
    assert!(rest.with_rest_basis_updates(&[update, update]).is_err());
    assert!(
        rest.with_rest_basis_updates(&[VisibilityBasisUpdate { slot: 1, ..update }])
            .is_err()
    );
    assert!(
        rest.with_rest_basis_updates(&[VisibilityBasisUpdate {
            bounds: [0.0, 0.0, 0.0, 1.0],
            ..update
        }])
        .is_err()
    );
    let next = rest.with_rest_basis_updates(&[update])?;
    assert!(
        next.with_pose_updates(&[(0, [0.0, 0.0, 0.0, 1.0])])
            .is_err()
    );
    assert!(next.with_motion_partition([1]).is_err());
    assert!(next.into_static().has_motion_slots());
    Ok(())
}
