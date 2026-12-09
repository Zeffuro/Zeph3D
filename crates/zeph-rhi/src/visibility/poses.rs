use std::sync::{Arc, OnceLock};

use anyhow::{Result, ensure};

use super::{
    ResidentVisibilityInstances, VisibilityInstance, translation::TranslatedValues,
    validate_instances,
};

const MAX_SPARSE_UPDATES: usize = 1024;

#[derive(Debug)]
pub(super) enum InstanceValues {
    Dense(Box<[VisibilityInstance]>),
    Translated(TranslatedValues),
    Sparse(SparsePoses),
}

#[derive(Debug)]
pub(super) struct SparsePoses {
    base: Arc<InstanceValues>,
    updates: Box<[(usize, VisibilityInstance)]>,
    resolved: OnceLock<Box<[VisibilityInstance]>>,
}

impl InstanceValues {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Dense(poses) => poses.len(),
            Self::Translated(poses) => poses.source.base().len(),
            Self::Sparse(poses) => poses.base.len(),
        }
    }

    pub(super) fn as_slice(&self) -> &[VisibilityInstance] {
        match self {
            Self::Dense(poses) => poses,
            Self::Translated(poses) => poses.as_slice(),
            Self::Sparse(poses) => poses
                .resolved
                .get_or_init(|| self.iter().copied().collect()),
        }
    }

    pub(super) fn instance(&self, slot: usize) -> &VisibilityInstance {
        let Self::Sparse(poses) = self else {
            return &self.as_slice()[slot];
        };
        match poses.updates.binary_search_by_key(&slot, |&(slot, _)| slot) {
            Ok(index) => &poses.updates[index].1,
            Err(_) => &poses.base.as_slice()[slot],
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &VisibilityInstance> {
        let (base, updates) = match self {
            Self::Sparse(poses) => (poses.base.as_slice(), poses.updates.as_ref()),
            other => (other.as_slice(), &[][..]),
        };
        let mut updates = updates.iter().peekable();
        base.iter().enumerate().map(move |(slot, rest)| {
            if updates.peek().is_some_and(|(next, _)| *next == slot) {
                &updates.next().unwrap().1
            } else {
                rest
            }
        })
    }
}

impl ResidentVisibilityInstances {
    /// Read one packed slot without resolving a contiguous pose buffer.
    pub fn instance(&self, slot: usize) -> &VisibilityInstance {
        self.values.instance(slot)
    }

    /// Iterate packed slots in their original order without copying the resident poses.
    pub fn iter(&self) -> impl Iterator<Item = &VisibilityInstance> {
        self.values.iter()
    }

    /// Update sorted, distinct moving slots while keeping the original rest anchors.
    pub fn with_pose_updates(&self, updates: &[(usize, [f32; 4])]) -> Result<Self> {
        self.update_poses(updates, false)
    }

    /// Update sorted, distinct moving slots and their camera-distance rest anchors.
    pub fn with_rest_pose_updates(&self, updates: &[(usize, [f32; 4])]) -> Result<Self> {
        self.update_poses(updates, true)
    }

    fn update_poses(&self, updates: &[(usize, [f32; 4])], rest: bool) -> Result<Self> {
        if updates.is_empty() {
            return Ok(self.clone());
        }
        ensure!(
            self.translation().is_none()
                && updates.is_sorted_by(|a, b| a.0 < b.0)
                && self.motion_partition().is_some_and(|partition| updates
                    .iter()
                    .all(|&(slot, _)| { slot < self.len() && partition.is_moving(slot) })),
            "pose updates require sorted, distinct moving slots"
        );
        let sparse_limit = MAX_SPARSE_UPDATES.min(self.len() / 4 + 1);
        if !rest
            && updates.len() > sparse_limit
            && let InstanceValues::Dense(base) = self.values.as_ref()
        {
            return self.update_dense_poses(base, updates, sparse_limit);
        }
        let (base, prior) = match self.values.as_ref() {
            InstanceValues::Sparse(poses) => (&poses.base, poses.updates.as_ref()),
            _ => (&self.values, &[][..]),
        };
        let mut next = self.clone();
        let mut poses = Vec::with_capacity(prior.len() + updates.len());
        let mut prior = prior.iter().copied().peekable();
        let mut changed = false;
        for &(slot, bounds) in updates {
            while prior.peek().is_some_and(|&(old_slot, _)| old_slot < slot) {
                poses.push(prior.next().unwrap());
            }
            let original = base.instance(slot);
            let before = if prior.peek().is_some_and(|&(old_slot, _)| old_slot == slot) {
                prior.next().unwrap().1
            } else {
                *original
            };
            let updated = if let Some(pose) = self.validated_pose_update(slot, before, bounds)? {
                changed = true;
                pose
            } else {
                before
            };
            if !same_bounds(original, &updated) {
                poses.push((slot, updated));
            }
            if rest
                && let Some(limits) = &mut next.camera_distances
                && limits[slot].is_some_and(|limit| limit.rest_center != bounds[..3])
            {
                Arc::make_mut(limits)[slot].as_mut().unwrap().rest_center =
                    [bounds[0], bounds[1], bounds[2]];
            }
        }
        poses.extend(prior);
        if changed {
            next.values = if poses.is_empty() {
                Arc::clone(base)
            } else if poses.len() > sparse_limit {
                let mut dense = base.as_slice().to_vec();
                for (slot, pose) in poses {
                    dense[slot] = pose;
                }
                Arc::new(InstanceValues::Dense(dense.into_boxed_slice()))
            } else {
                Arc::new(InstanceValues::Sparse(SparsePoses {
                    base: Arc::clone(base),
                    updates: poses.into_boxed_slice(),
                    resolved: OnceLock::new(),
                }))
            };
        }
        Ok(next)
    }

    fn update_dense_poses(
        &self,
        base: &[VisibilityInstance],
        updates: &[(usize, [f32; 4])],
        sparse_limit: usize,
    ) -> Result<Self> {
        let mut sparse = Vec::with_capacity(sparse_limit + 1);
        let mut updates = updates.iter().copied();
        for (slot, bounds) in updates.by_ref() {
            if let Some(pose) = self.validated_pose_update(slot, base[slot], bounds)? {
                sparse.push((slot, pose));
                if sparse.len() > sparse_limit {
                    break;
                }
            }
        }
        if sparse.is_empty() {
            return Ok(self.clone());
        }
        let mut next = self.clone();
        next.values = if sparse.len() > sparse_limit {
            let mut dense = base.to_vec();
            for (slot, pose) in sparse {
                dense[slot] = pose;
            }
            for (slot, bounds) in updates {
                if let Some(pose) = self.validated_pose_update(slot, base[slot], bounds)? {
                    dense[slot] = pose;
                }
            }
            Arc::new(InstanceValues::Dense(dense.into_boxed_slice()))
        } else {
            Arc::new(InstanceValues::Sparse(SparsePoses {
                base: Arc::clone(&self.values),
                updates: sparse.into_boxed_slice(),
                resolved: OnceLock::new(),
            }))
        };
        Ok(next)
    }

    fn validated_pose_update(
        &self,
        slot: usize,
        before: VisibilityInstance,
        bounds: [f32; 4],
    ) -> Result<Option<VisibilityInstance>> {
        self.validate_basis_bounds(slot, bounds)?;
        let updated = VisibilityInstance {
            center_half_size: bounds,
            ..before
        };
        if same_bounds(&before, &updated) {
            return Ok(None);
        }
        validate_instances(std::slice::from_ref(&updated))?;
        Ok(Some(updated))
    }
}

fn same_bounds(a: &VisibilityInstance, b: &VisibilityInstance) -> bool {
    a.center_half_size.map(f32::to_bits) == b.center_half_size.map(f32::to_bits)
}

#[cfg(test)]
mod tests;
