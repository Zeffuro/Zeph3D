use std::sync::Arc;

use anyhow::{Result, ensure};

use super::{
    InstanceValues, MAX_AUTHORED_GROUPS, MAX_RESIDENT_VISIBILITY_INSTANCES,
    ResidentVisibilityInstances, VisibilityBasisUpdate, VisibilityInstance, validate_instances,
};

impl ResidentVisibilityInstances {
    /// Populate trailing empty groups. While entity identities match, pass the previous authored
    /// prefix together with the combined snapshot built from it. Only moving slots in that
    /// combined snapshot may have changed since it was built.
    pub fn with_runtime_group_members(
        &self,
        group_sizes: &[usize],
        placements: &[VisibilityBasisUpdate],
        previous: Option<(&Self, &Self)>,
    ) -> Result<Self> {
        let start = self.len();
        let ends = self.group_ends();
        let first = ends.len().saturating_sub(group_sizes.len());
        ensure!(
            group_sizes.len() <= ends.len()
                && first.checked_sub(1).map_or(0, |previous| ends[previous]) as usize == start
                && ends[first..].iter().all(|&end| end as usize == start)
                && self.translation().is_none(),
            "runtime placements require trailing empty authored groups"
        );
        ensure!(
            group_sizes
                .iter()
                .try_fold(0_usize, |sum, &size| sum.checked_add(size))
                == Some(placements.len()),
            "runtime placement groups do not match their slots"
        );
        self.validate_runtime_placements(placements)?;
        let mut ends = ends.to_vec();
        let mut end = start;
        for (group_end, size) in ends[first..].iter_mut().zip(group_sizes) {
            end += size;
            *group_end = end as u32;
        }
        let previous = previous.filter(|(prefix, _)| self.shares_authored_slot_order(prefix));
        let same_static_poses = previous.is_some_and(|(prefix, _)| {
            self.shares_static_poses(prefix) || self.same_snapshot(prefix)
        });
        self.place_runtime_members(
            ends,
            placements,
            previous.map(|(_, combined)| combined),
            same_static_poses,
        )
    }

    /// Append one group for each live placement with its own deformed geometry.
    pub fn with_appended_runtime_groups(
        &self,
        placements: &[VisibilityBasisUpdate],
        same_members_as: Option<&Self>,
    ) -> Result<Self> {
        self.validate_runtime_placements(placements)?;
        let groups = self.group_ends();
        ensure!(
            self.group_ends.is_some()
                && groups.len() + placements.len() <= MAX_AUTHORED_GROUPS
                && self.translation().is_none(),
            "runtime groups exceed the authored geometry layout"
        );
        let mut ends = groups.to_vec();
        ends.extend((1..=placements.len()).map(|offset| (self.len() + offset) as u32));
        self.place_runtime_members(ends, placements, same_members_as, false)
    }

    fn validate_runtime_placements(&self, placements: &[VisibilityBasisUpdate]) -> Result<()> {
        let start = self.len();
        let count = start.saturating_add(placements.len());
        ensure!(
            count <= MAX_RESIDENT_VISIBILITY_INSTANCES
                && (start..count)
                    .zip(placements)
                    .all(|(slot, pose)| slot == pose.slot),
            "runtime placement groups do not match their slots"
        );
        Ok(())
    }

    fn place_runtime_members(
        &self,
        ends: Vec<u32>,
        placements: &[VisibilityBasisUpdate],
        same_members_as: Option<&Self>,
        same_static_poses: bool,
    ) -> Result<Self> {
        if placements.is_empty() {
            return Ok(self.clone());
        }

        let start = self.len();
        let count = start + placements.len();
        let mut next = self.clone();
        let mut values = Vec::with_capacity(count);
        values.extend(self.iter().copied());
        values.extend(placements.iter().map(|pose| VisibilityInstance {
            center_half_size: pose.bounds,
            color: [1.0; 4],
        }));
        validate_instances(&values[start..])?;
        next.values = Arc::new(InstanceValues::Dense(values.into_boxed_slice()));
        let mut bases = self.bases().to_vec();
        bases.extend(
            placements
                .iter()
                .filter_map(|pose| pose.basis.map(|basis| (pose.slot, basis))),
        );
        next.bases = (!bases.is_empty()).then(|| Arc::from(bases));
        for pose in placements {
            next.validate_basis_bounds(pose.slot, pose.bounds)?;
        }
        let previous = same_members_as.filter(|prior| prior.group_ends() == ends);
        next.group_ends = Some(
            previous
                .and_then(|prior| prior.group_ends.clone())
                .unwrap_or_else(|| Arc::new(ends)),
        );
        if let Some(distances) = self.camera_distances.as_deref() {
            let mut distances = distances.to_vec();
            distances.resize(count, None);
            next.camera_distances = Some(Arc::from(distances));
        }
        next.motion_slots = Some(Arc::new(()));
        // Every appended slot moves. The authored prefix certifies the remaining static records.
        if same_static_poses
            && let Some(partition) = previous.and_then(|prior| prior.motion_partition.as_ref())
        {
            next.motion_partition = Some(Arc::clone(partition));
            return Ok(next);
        }
        let moving = self
            .motion_partition()
            .into_iter()
            .flat_map(|partition| partition.moving_slots().iter().copied());
        next.with_motion_partition(moving.chain(start..count))
    }

    pub fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.values, &other.values)
            && self.shares_authored_slot_order(other)
            && self.same_active_slots(other)
            && self.same_bases(other)
            && self.camera_distance_filter == other.camera_distance_filter
            && self.same_camera_distances(other)
            && match (&self.motion_partition, &other.motion_partition) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => self.has_motion_slots() == other.has_motion_slots(),
                _ => false,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_group_members_preserve_authored_slots_and_invalidate_previous_layout() -> Result<()>
    {
        let authored = ResidentVisibilityInstances::new_partitioned_authored_groups(
            vec![
                vec![VisibilityInstance {
                    center_half_size: [10.0, 0.0, 0.0, 1.0],
                    color: [0.5, 0.0, 0.0, 1.0],
                }],
                Vec::new(),
                Vec::new(),
            ],
            [0],
        )?
        .with_inactive_slots(&[0])?;
        let pose = VisibilityBasisUpdate {
            slot: 1,
            bounds: [20.0, 0.0, 0.0, 1.0],
            basis: None,
        };
        let placed = authored.with_runtime_group_members(&[0, 1], &[pose], None)?;
        let replacement = authored.with_runtime_group_members(&[0, 1], &[pose], None)?;
        assert_eq!(placed.group_ends(), &[1, 1, 2]);
        assert_eq!(placed.group_for_slot(1), 2);
        assert_eq!(placed.instance(0).color, authored.instance(0).color);
        assert!(!placed.slot_active(0));
        assert!(placed.slot_active(1));
        assert!(!placed.shares_authored_slot_order(&replacement));
        let repeated =
            authored.with_runtime_group_members(&[0, 1], &[pose], Some((&authored, &placed)))?;
        assert!(placed.shares_authored_slot_order(&repeated));
        let moved = placed.with_rest_pose_updates(&[(1, [30.0, 0.0, 0.0, 1.0])])?;
        assert!(moved.shares_authored_slot_order(&placed));
        assert_eq!(moved.instance(1).center_half_size[0], 30.0);
        assert!(
            authored
                .with_runtime_group_members(&[1, 1], &[pose], None)
                .is_err()
        );
        assert!(
            authored
                .with_runtime_group_members(&[0, 0, 1], &[pose], None)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn runtime_group_partition_reuses_only_certified_static_records() -> Result<()> {
        let authored = ResidentVisibilityInstances::new_partitioned_authored_groups(
            vec![
                vec![
                    VisibilityInstance {
                        center_half_size: [10.0, 0.0, 0.0, 1.0],
                        color: [1.0; 4],
                    },
                    VisibilityInstance {
                        center_half_size: [20.0, 0.0, 0.0, 1.0],
                        color: [1.0; 4],
                    },
                ],
                Vec::new(),
                Vec::new(),
            ],
            [0],
        )?;
        let mut pose = VisibilityBasisUpdate {
            slot: 2,
            bounds: [30.0, 0.0, 0.0, 1.0],
            basis: None,
        };
        let prior = authored.with_runtime_group_members(&[1, 0], &[pose], None)?;
        let moved = authored
            .with_rest_pose_updates(&[(0, [11.0, 0.0, 0.0, 1.0])])?
            .with_inactive_slots(&[0])?;
        pose.bounds[0] = 31.0;
        let repeated =
            moved.with_runtime_group_members(&[1, 0], &[pose], Some((&authored, &prior)))?;
        assert!(repeated.shares_authored_slot_order(&prior));
        assert!(repeated.shares_static_poses(&prior));
        assert!(!repeated.same_snapshot(&prior));
        assert!(!repeated.same_motion_slots(&prior));
        assert!(!repeated.slot_active(0));
        assert_eq!(repeated.instance(0).center_half_size[0], 11.0);
        assert_eq!(repeated.instance(1).center_half_size[0], 20.0);
        assert_eq!(repeated.instance(2).center_half_size[0], 31.0);

        let changed_static = moved.with_rest_bounds(1, [21.0, 0.0, 0.0, 1.0])?;
        let combined = changed_static.with_runtime_group_members(
            &[1, 0],
            &[pose],
            Some((&moved, &repeated)),
        )?;
        assert!(combined.shares_authored_slot_order(&repeated));
        assert!(!combined.shares_static_poses(&repeated));
        assert_eq!(combined.motion_partition(), repeated.motion_partition());
        assert_eq!(combined.instance(1).center_half_size[0], 21.0);

        let promoted = moved.with_motion_partition([0, 1])?;
        let combined =
            promoted.with_runtime_group_members(&[1, 0], &[pose], Some((&moved, &repeated)))?;
        assert!(!combined.shares_static_poses(&repeated));
        assert!(combined.motion_partition().unwrap().is_moving(1));
        let regrouped =
            moved.with_runtime_group_members(&[0, 1], &[pose], Some((&moved, &repeated)))?;
        assert!(!regrouped.shares_static_poses(&repeated));
        assert!(!regrouped.shares_authored_slot_order(&repeated));
        let replaced = moved.with_runtime_group_members(&[1, 0], &[pose], None)?;
        assert!(!replaced.shares_static_poses(&repeated));
        assert!(!replaced.shares_authored_slot_order(&repeated));
        Ok(())
    }
}
