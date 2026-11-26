use std::sync::Arc;

use anyhow::{Context, Result, ensure};

use super::{ResidentVisibilityInstances, VisibilityInstance};

#[derive(Debug)]
pub struct VisibilityMotionPartition {
    moving: Box<[bool]>,
    moving_count: usize,
}

impl VisibilityMotionPartition {
    fn new(count: usize, moving_slots: impl IntoIterator<Item = usize>) -> Result<Self> {
        let mut moving = vec![false; count].into_boxed_slice();
        let mut moving_count = 0;
        for slot in moving_slots {
            let flag = moving
                .get_mut(slot)
                .context("moving visibility slot out of range")?;
            ensure!(!*flag, "duplicate moving visibility slot");
            *flag = true;
            moving_count += 1;
        }
        ensure!(
            moving_count > 0,
            "visibility motion partition has no moving slots"
        );
        Ok(Self {
            moving,
            moving_count,
        })
    }

    pub fn is_moving(&self, slot: usize) -> bool {
        self.moving[slot]
    }

    pub fn has_static_casters(&self) -> bool {
        self.moving_count < self.moving.len()
    }

    pub(super) fn preserves_static_poses(
        &self,
        old: &[VisibilityInstance],
        new: &[VisibilityInstance],
    ) -> bool {
        self.moving
            .iter()
            .zip(old.iter().zip(new))
            .all(|(&moving, (old, new))| {
                moving || bytemuck::bytes_of(old) == bytemuck::bytes_of(new)
            })
    }
}

impl ResidentVisibilityInstances {
    pub fn new_partitioned_authored_groups(
        groups: Vec<Vec<VisibilityInstance>>,
        moving_slots: impl IntoIterator<Item = usize>,
    ) -> Result<Self> {
        let mut resident = Self::new_moving_authored_groups(groups)?;
        resident.motion_partition = Some(Arc::new(VisibilityMotionPartition::new(
            resident.len(),
            moving_slots,
        )?));
        Ok(resident)
    }

    pub fn motion_partition(&self) -> Option<&VisibilityMotionPartition> {
        self.motion_partition.as_deref()
    }

    /// The partition's identity certifies unchanged static records across its snapshots.
    pub fn shares_static_poses(&self, other: &Self) -> bool {
        self.motion_partition
            .as_ref()
            .zip(other.motion_partition.as_ref())
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }
}

#[cfg(test)]
mod tests {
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
}
