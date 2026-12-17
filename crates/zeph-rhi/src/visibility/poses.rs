use std::sync::{Arc, OnceLock};

use anyhow::{Result, ensure};

use super::{
    ResidentVisibilityInstances, VisibilityInstance, VisibilityView, translation::TranslatedValues,
    validate_instance_bounds,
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
    indices: Box<[u16]>,
    resolved: OnceLock<Box<[VisibilityInstance]>>,
}

impl SparsePoses {
    pub(super) fn select(&self, view: &VisibilityView, visible: &mut Vec<u32>) {
        view.select_patched(self.base.as_slice(), &self.updates, visible);
    }

    fn new(base: &Arc<InstanceValues>, updates: Vec<(usize, VisibilityInstance)>) -> Self {
        const { assert!(MAX_SPARSE_UPDATES <= u16::MAX as usize) };
        debug_assert!(updates.len() <= MAX_SPARSE_UPDATES);
        // Bound the lookup table to one instance's worth of storage per edit.
        let mut indices = Box::default();
        if updates.len() >= 32 && base.len() <= updates.len() * 16 {
            indices = vec![u16::MAX; base.len()].into_boxed_slice();
            for (index, &(slot, _)) in updates.iter().enumerate() {
                indices[slot] = index as u16;
            }
        }
        Self {
            base: Arc::clone(base),
            updates: updates.into_boxed_slice(),
            indices,
            resolved: OnceLock::new(),
        }
    }

    fn instance(&self, slot: usize) -> &VisibilityInstance {
        let index = if self.indices.is_empty() {
            self.updates
                .binary_search_by_key(&slot, |&(slot, _)| slot)
                .ok()
        } else {
            let index = self.indices[slot];
            (index != u16::MAX).then_some(usize::from(index))
        };
        match index {
            Some(index) => &self.updates[index].1,
            None => &self.base.as_slice()[slot],
        }
    }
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
                .get_or_init(|| copy_with_edits(poses.base.as_slice(), &poses.updates)),
        }
    }

    pub(super) fn instance(&self, slot: usize) -> &VisibilityInstance {
        let Self::Sparse(poses) = self else {
            return &self.as_slice()[slot];
        };
        poses.instance(slot)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &VisibilityInstance> {
        let (base, updates) = match self {
            Self::Sparse(poses) => (poses.base.as_slice(), poses.updates.as_ref()),
            other => (other.as_slice(), &[][..]),
        };
        merged_poses(base, 0, updates)
    }
}

fn copy_with_edits(
    base: &[VisibilityInstance],
    edits: &[(usize, VisibilityInstance)],
) -> Box<[VisibilityInstance]> {
    // Large Windows x64 copies can switch to streaming stores just before we edit and read them.
    let mut dense = if cfg!(all(target_os = "windows", target_arch = "x86_64"))
        && size_of_val(base) >= 1024 * 1024
    {
        let mut rows = Vec::with_capacity(base.len());
        for chunk in base.chunks(32 * 1024 / size_of::<VisibilityInstance>()) {
            rows.extend_from_slice(chunk);
        }
        rows.into_boxed_slice()
    } else {
        Box::<[_]>::from(base)
    };
    for &(slot, pose) in edits {
        dense[slot] = pose;
    }
    dense
}

fn merged_poses<'a>(
    base: &'a [VisibilityInstance],
    start: usize,
    edits: &'a [(usize, VisibilityInstance)],
) -> impl ExactSizeIterator<Item = &'a VisibilityInstance> {
    let mut updates = edits.iter().peekable();
    base.iter().enumerate().map(move |(index, rest)| {
        if updates
            .peek()
            .is_some_and(|(next, _)| *next == start + index)
        {
            &updates.next().unwrap().1
        } else {
            rest
        }
    })
}

impl ResidentVisibilityInstances {
    fn pose_base(&self) -> (&Arc<InstanceValues>, &[(usize, VisibilityInstance)]) {
        match self.values.as_ref() {
            InstanceValues::Sparse(poses) => (&poses.base, &poses.updates),
            _ => (&self.values, &[]),
        }
    }

    /// Contiguous replacement for packed poses, including slots restored to the shared base.
    /// Fall back to the full snapshot when no shared edit span is available.
    pub fn pose_patch_from(
        &self,
        previous: &Self,
    ) -> Option<(usize, impl ExactSizeIterator<Item = &VisibilityInstance>)> {
        let (base, edits) = self.pose_base();
        let (old_base, prior) = previous.pose_base();
        if !Arc::ptr_eq(base, old_base) || !matches!(base.as_ref(), InstanceValues::Dense(_)) {
            return None;
        }
        let start = edits
            .first()
            .into_iter()
            .chain(prior.first())
            .map(|e| e.0)
            .min()?;
        let end = edits
            .last()
            .into_iter()
            .chain(prior.last())
            .map(|e| e.0)
            .max()?;
        Some((
            start,
            merged_poses(&base.as_slice()[start..=end], start, edits),
        ))
    }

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
        // A disabled filter still needs fresh rest anchors when enabled again.
        if (!rest || self.camera_distances.is_none())
            && let InstanceValues::Dense(base) = self.values.as_ref()
        {
            return self.update_dense_poses(base, updates, sparse_limit);
        }
        let (base, prior) = self.pose_base();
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
                Arc::new(InstanceValues::Dense(copy_with_edits(
                    base.as_slice(),
                    &poses,
                )))
            } else {
                Arc::new(InstanceValues::Sparse(SparsePoses::new(base, poses)))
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
        let mut sparse = Vec::with_capacity(updates.len().min(sparse_limit + 1));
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
            let mut dense = copy_with_edits(base, &sparse);
            for (slot, bounds) in updates {
                if self.bases.is_some() {
                    self.validate_basis_bounds(slot, bounds)?;
                }
                validate_instance_bounds(bounds)?;
                dense[slot].center_half_size = bounds;
            }
            Arc::new(InstanceValues::Dense(dense))
        } else {
            Arc::new(InstanceValues::Sparse(SparsePoses::new(
                &self.values,
                sparse,
            )))
        };
        Ok(next)
    }

    fn validated_pose_update(
        &self,
        slot: usize,
        before: VisibilityInstance,
        bounds: [f32; 4],
    ) -> Result<Option<VisibilityInstance>> {
        if self.bases.is_some() {
            self.validate_basis_bounds(slot, bounds)?;
        }
        let updated = VisibilityInstance {
            center_half_size: bounds,
            ..before
        };
        if same_bounds(&before, &updated) {
            return Ok(None);
        }
        validate_instance_bounds(bounds)?;
        Ok(Some(updated))
    }
}

fn same_bounds(a: &VisibilityInstance, b: &VisibilityInstance) -> bool {
    a.center_half_size.map(f32::to_bits) == b.center_half_size.map(f32::to_bits)
}

#[cfg(test)]
mod tests;
