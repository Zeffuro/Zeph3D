use glam::Mat4;
use zeph_rhi::{ResidentVisibilityInstances, VisibilityBasis};

use super::{AuthoredIndexed, Projector};

pub(super) struct IndexedReceivers {
    pub(super) rigid_revision: u64,
    pub(super) wind_rest_revision: u64,
    pub(super) instances: ResidentVisibilityInstances,
    pub(super) eye: Option<[f32; 4]>,
    pub(super) projectors: Vec<ProjectorReceivers>,
    pub(super) dirty: Vec<bool>,
    scratch: ProjectorReceivers,
    moving_picks: Vec<u32>,
}

#[derive(Default)]
pub(super) struct ProjectorReceivers {
    stationary: Vec<IndexedReceiver>,
    moving: Vec<IndexedReceiver>,
    moving_picks: Vec<u32>,
}

#[derive(Clone, Copy)]
pub(in crate::presenter) struct IndexedReceiver {
    pub(in crate::presenter) order: u32,
    pub(in crate::presenter) slot: u32,
    pub(in crate::presenter) start: u32,
    pub(in crate::presenter) end: u32,
}

#[derive(Clone, Copy)]
pub(super) struct ReceiverView<'a> {
    pub(super) instances: &'a ResidentVisibilityInstances,
    pub(super) eye: Option<&'a [f32; 4]>,
}

impl ReceiverView<'_> {
    pub(super) fn visible(self, receiver: &IndexedReceiver) -> bool {
        self.eye.is_none_or(|eye| {
            self.instances
                .camera_distance_visible(receiver.slot as usize, eye)
        })
    }

    fn matches<'a>(
        self,
        previous: impl Iterator<Item = &'a IndexedReceiver>,
        current: ReceiverView<'_>,
        next: impl Iterator<Item = &'a IndexedReceiver>,
        compare_order: bool,
    ) -> bool {
        let mut next = next.filter(|receiver| current.visible(receiver));
        let basis_bits =
            |basis: VisibilityBasis| basis.columns().map(|column| column.map(f32::to_bits));
        for before in previous.filter(|receiver| self.visible(receiver)) {
            let Some(after) = next.next() else {
                return false;
            };
            let (old_slot, new_slot) = (before.slot as usize, after.slot as usize);
            if (compare_order && before.order != after.order)
                || before.start != after.start
                || before.end != after.end
                || self
                    .instances
                    .instance(old_slot)
                    .center_half_size
                    .map(f32::to_bits)
                    != current
                        .instances
                        .instance(new_slot)
                        .center_half_size
                        .map(f32::to_bits)
                || self.instances.basis(old_slot).copied().map(basis_bits)
                    != current.instances.basis(new_slot).copied().map(basis_bits)
            {
                return false;
            }
        }
        next.next().is_none()
    }
}

impl ProjectorReceivers {
    pub(super) fn in_order(&self) -> impl Iterator<Item = &IndexedReceiver> {
        let mut stationary = self.stationary.iter().peekable();
        let mut moving = self.moving.iter().peekable();
        std::iter::from_fn(move || match (stationary.peek(), moving.peek()) {
            (Some(a), Some(b)) if a.order < b.order => stationary.next(),
            (_, Some(_)) => moving.next(),
            _ => stationary.next(),
        })
    }
}

impl IndexedReceivers {
    pub(super) fn new(view: ReceiverView<'_>, eye: Option<[f32; 4]>, count: usize) -> Self {
        Self {
            rigid_revision: 0,
            wind_rest_revision: 0,
            instances: view.instances.clone(),
            eye,
            projectors: (0..count).map(|_| ProjectorReceivers::default()).collect(),
            dirty: vec![false; count],
            scratch: ProjectorReceivers::default(),
            moving_picks: Vec::new(),
        }
    }

    pub(super) fn match_projectors(
        &mut self,
        indexed: &AuthoredIndexed,
        previous_poses: &[Option<Mat4>],
        poses: &[Option<Mat4>],
        current: ReceiverView<'_>,
        geometry_changed: bool,
    ) -> bool {
        zeph_profile::scope!("Match indexed decal receivers");
        let prior = ReceiverView {
            instances: &self.instances,
            eye: self.eye.as_ref(),
        };
        let same_snapshot = current.instances.same_snapshot(prior.instances);
        let partition = current.instances.motion_partition();
        let same_partition = current.instances.shares_static_poses(prior.instances)
            && current
                .instances
                .shares_authored_slot_order(prior.instances);
        let reuse_stationary = same_partition && !geometry_changed;
        if !reuse_stationary {
            self.moving_picks.clear();
            if let Some(partition) = partition {
                indexed.collect_moving_decal_picks(partition, &mut self.moving_picks);
            }
        }
        let wind_receivers = indexed.has_decal_wind_receivers();
        let wind_rest_revision = indexed.decal_wind_rest_revision();
        let wind_moved = self.wind_rest_revision != wind_rest_revision;
        for (index, (&pose, previous)) in poses.iter().zip(&mut self.projectors).enumerate() {
            let projector_changed = previous_poses.get(index) != Some(&pose);
            let force_rebuild = geometry_changed || projector_changed;
            let dirty = &mut self.dirty[index];
            if same_snapshot && !force_rebuild && !wind_moved {
                *dirty = prior.eye != current.eye
                    && previous
                        .in_order()
                        .any(|receiver| prior.visible(receiver) != current.visible(receiver));
                continue;
            }
            let keep_stationary = reuse_stationary && !projector_changed;
            self.scratch.moving.clear();
            self.scratch.stationary.clear();
            let refresh_wind_candidates = wind_receivers && (!keep_stationary || wind_moved);
            if refresh_wind_candidates {
                previous.moving_picks.clear();
            }
            if let Some(projector) = pose.and_then(Projector::new) {
                let (center, extent) = projector.bounds();
                if refresh_wind_candidates {
                    indexed.filter_wind_decal_picks(
                        &self.moving_picks,
                        center,
                        extent,
                        &mut previous.moving_picks,
                    );
                }
                let moving_picks = if wind_receivers {
                    &previous.moving_picks
                } else {
                    &self.moving_picks
                };
                indexed.collect_decal_receivers(
                    center,
                    extent,
                    current.instances,
                    keep_stationary.then_some(moving_picks.as_slice()),
                    |receiver| {
                        if keep_stationary
                            || partition.is_some_and(|p| p.is_moving(receiver.slot as usize))
                        {
                            self.scratch.moving.push(receiver);
                        } else {
                            self.scratch.stationary.push(receiver);
                        }
                    },
                );
            }
            if keep_stationary {
                // Static distance limits can change independently of the motion partition.
                *dirty = ((prior.eye.is_some() || current.eye.is_some())
                    && previous
                        .stationary
                        .iter()
                        .any(|receiver| prior.visible(receiver) != current.visible(receiver)))
                    || !prior.matches(
                        previous.moving.iter(),
                        current,
                        self.scratch.moving.iter(),
                        true,
                    );
                std::mem::swap(&mut previous.moving, &mut self.scratch.moving);
            } else {
                *dirty = force_rebuild
                    || !prior.matches(previous.in_order(), current, self.scratch.in_order(), false);
                std::mem::swap(&mut previous.stationary, &mut self.scratch.stationary);
                std::mem::swap(&mut previous.moving, &mut self.scratch.moving);
            }
        }
        self.wind_rest_revision = wind_rest_revision;
        self.dirty.iter().any(|&dirty| dirty)
    }
}
