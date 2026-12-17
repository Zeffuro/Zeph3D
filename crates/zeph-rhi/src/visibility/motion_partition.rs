use std::sync::Arc;

use anyhow::{Context, Result, ensure};

use super::{InstanceValues, ResidentVisibilityInstances, VisibilityInstance, validate_instances};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibilityMotionPartition {
    moving: Box<[bool]>,
    moving_slots: Box<[usize]>,
}

impl VisibilityMotionPartition {
    fn new(count: usize, moving_slots: impl IntoIterator<Item = usize>) -> Result<Self> {
        let mut moving = vec![false; count].into_boxed_slice();
        let mut slots = Vec::new();
        for slot in moving_slots {
            let flag = moving
                .get_mut(slot)
                .context("moving visibility slot out of range")?;
            ensure!(!*flag, "duplicate moving visibility slot");
            *flag = true;
            slots.push(slot);
        }
        ensure!(
            !slots.is_empty(),
            "visibility motion partition has no moving slots"
        );
        slots.sort_unstable();
        Ok(Self {
            moving,
            moving_slots: slots.into_boxed_slice(),
        })
    }

    pub fn is_moving(&self, slot: usize) -> bool {
        self.moving[slot]
    }

    pub fn has_static_casters(&self) -> bool {
        self.moving_slots.len() < self.moving.len()
    }

    pub fn moving_slots(&self) -> &[usize] {
        &self.moving_slots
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
    /// Replace one authored rest pose while preserving its visibility group and slot flags.
    pub fn with_rest_bounds(&self, slot: usize, bounds: [f32; 4]) -> Result<Self> {
        ensure!(self.translation().is_none(), "expected authored rest poses");
        self.validate_basis_bounds(slot, bounds)?;
        let current = *self
            .as_slice()
            .get(slot)
            .context("visibility slot out of range")?;
        if current.center_half_size.map(f32::to_bits) == bounds.map(f32::to_bits) {
            return Ok(self.clone());
        }
        let replacement = VisibilityInstance {
            center_half_size: bounds,
            ..current
        };
        validate_instances(std::slice::from_ref(&replacement))?;
        let mut next = self.clone();
        let mut values = self.as_slice().to_vec();
        values[slot] = replacement;
        next.values = Arc::new(InstanceValues::Dense(values.into_boxed_slice()));
        // A motion partition's identity certifies all static records.
        if let Some(partition) = &mut next.motion_partition
            && !partition.is_moving(slot)
        {
            let _ = Arc::make_mut(partition);
            next.motion_slots = Some(Arc::new(()));
        }
        if let Some(limits) = &mut next.camera_distances
            && limits[slot].is_some_and(|limit| limit.rest_center != bounds[..3])
        {
            let anchor = Arc::make_mut(limits)[slot].as_mut().unwrap();
            anchor.rest_center = [bounds[0], bounds[1], bounds[2]];
        }
        Ok(next)
    }

    pub fn new_partitioned_authored_groups(
        groups: Vec<Vec<VisibilityInstance>>,
        moving_slots: impl IntoIterator<Item = usize>,
    ) -> Result<Self> {
        Self::new_moving_authored_groups(groups)?.with_motion_partition(moving_slots)
    }

    /// Declare the slots allowed to change in subsequent snapshots.
    pub fn with_motion_partition(
        &self,
        moving_slots: impl IntoIterator<Item = usize>,
    ) -> Result<Self> {
        let partition = VisibilityMotionPartition::new(self.len(), moving_slots)?;
        ensure!(
            self.inactive_slots()
                .iter()
                .all(|&slot| partition.is_moving(slot)),
            "inactive visibility slots must remain moving"
        );
        ensure!(
            self.bases()
                .iter()
                .all(|&(slot, _)| partition.is_moving(slot)),
            "basis overrides must remain moving"
        );
        let mut resident = self.clone();
        resident.motion_slots.get_or_insert_with(|| Arc::new(()));
        if self.motion_partition() != Some(&partition) {
            resident.motion_partition = Some(Arc::new(partition));
        }
        Ok(resident)
    }

    pub fn motion_partition(&self) -> Option<&VisibilityMotionPartition> {
        self.motion_partition.as_deref()
    }

    /// Replace the inactive slots without changing their positions or group layout.
    pub fn with_inactive_slots(&self, slots: &[usize]) -> Result<Self> {
        ensure!(
            slots.is_sorted_by(|a, b| a < b),
            "inactive slots must be sorted and unique"
        );
        ensure!(
            slots.iter().all(|&slot| {
                slot < self.len()
                    && self
                        .motion_partition()
                        .is_some_and(|partition| partition.is_moving(slot))
            }),
            "only moving visibility slots can be inactive"
        );
        let mut resident = self.clone();
        if slots != self.inactive_slots() {
            resident.inactive_slots = (!slots.is_empty()).then(|| Arc::from(slots));
        }
        Ok(resident)
    }

    pub fn slot_active(&self, slot: usize) -> bool {
        slot < self.len() && self.inactive_slots().binary_search(&slot).is_err()
    }

    pub fn has_inactive_slots(&self) -> bool {
        !self.inactive_slots().is_empty()
    }

    pub fn same_active_slots(&self, other: &Self) -> bool {
        let a = self.inactive_slots();
        let b = other.inactive_slots();
        self.len() == other.len() && (std::ptr::eq(a, b) || a == b)
    }

    pub(super) fn inactive_slots(&self) -> &[usize] {
        self.inactive_slots.as_deref().unwrap_or_default()
    }

    pub(super) fn active_slots(&self) -> impl Iterator<Item = usize> + '_ {
        self.inactive_slots()
            .iter()
            .copied()
            .chain(std::iter::once(self.len()))
            .scan(0, |start, next| {
                let active = *start..next;
                *start = next + 1;
                Some(active)
            })
            .flatten()
    }

    /// Retire the motion partition once every slot is active.
    pub fn into_static(mut self) -> Self {
        if self.inactive_slots().is_empty() && self.bases().is_empty() {
            self.motion_slots = None;
            self.motion_partition = None;
        }
        self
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
mod tests;
