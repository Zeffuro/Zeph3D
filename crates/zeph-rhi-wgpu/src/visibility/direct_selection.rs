use std::ops::Range;

use zeph_rhi::{ResidentVisibilityInstances, VisibilityFrame, VisibilityInstance, VisibilityView};

#[derive(Default)]
pub(super) struct DirectSelection {
    key: Option<(ResidentVisibilityInstances, VisibilityView)>,
    static_slots: Vec<u32>,
    moving_slots: Vec<u32>,
    next_moving_slots: Vec<u32>,
    packed_slots: Vec<usize>,
    changed: Vec<Range<usize>>,
}

impl DirectSelection {
    pub(super) fn invalidate(&mut self) {
        self.key = None;
    }

    /// Returns true when the packed source slots still describe the new frame.
    pub(super) fn select(&mut self, batch: VisibilityFrame<'_>, slots: &mut Vec<u32>) -> bool {
        let resident = batch.resident_instances().unwrap();
        let partition = resident.motion_partition().unwrap();
        let same_static = self.key.as_ref().is_some_and(|(previous, view)| {
            previous.shares_static_poses(resident)
                && previous.same_motion_slots(resident)
                && same_selection_view(resident, *view, batch.view)
        });
        if !same_static {
            batch.select_camera(slots);
            self.static_slots.clear();
            self.moving_slots.clear();
            self.packed_slots.clear();
            for (packed, &slot) in slots.iter().enumerate() {
                if partition.is_moving(slot as usize) {
                    self.moving_slots.push(slot);
                    self.packed_slots.push(packed);
                } else {
                    self.static_slots.push(slot);
                }
            }
            self.key = Some((resident.clone(), batch.view));
            return false;
        }
        self.next_moving_slots.clear();
        self.next_moving_slots.extend(
            partition
                .moving_slots()
                .iter()
                .copied()
                .filter(|&slot| batch.camera_contains(slot))
                .map(|slot| slot as u32),
        );
        let unchanged = self.moving_slots == self.next_moving_slots;
        if !unchanged {
            std::mem::swap(&mut self.moving_slots, &mut self.next_moving_slots);
            slots.clear();
            self.packed_slots.clear();
            let mut stationary = self.static_slots.iter().copied().peekable();
            for &moving in &self.moving_slots {
                while let Some(slot) = stationary.next_if(|&slot| slot < moving) {
                    slots.push(slot);
                }
                self.packed_slots.push(slots.len());
                slots.push(moving);
            }
            slots.extend(stationary);
        }
        self.key = Some((resident.clone(), batch.view));
        unchanged
    }

    pub(super) fn patch(
        &mut self,
        batch: VisibilityFrame<'_>,
        slots: &[u32],
        poses: &mut [VisibilityInstance],
    ) -> &[Range<usize>] {
        self.changed.clear();
        for &packed in &self.packed_slots {
            let slot = slots[packed];
            let incoming = batch.instance(slot as usize);
            if bytemuck::bytes_of(&poses[packed]) == bytemuck::bytes_of(incoming) {
                continue;
            }
            poses[packed] = *incoming;
            if let Some(last) = self.changed.last_mut().filter(|last| last.end == packed) {
                last.end += 1;
            } else {
                self.changed.push(packed..packed + 1);
            }
        }
        &self.changed
    }
}

pub(super) fn same_selection_view(
    resident: &ResidentVisibilityInstances,
    previous: VisibilityView,
    incoming: VisibilityView,
) -> bool {
    previous.clip_from_world() == incoming.clip_from_world()
        && (!resident.has_camera_distances() || previous.eye() == incoming.eye())
}

#[cfg(test)]
mod tests;
