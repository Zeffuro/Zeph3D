use std::{f64::consts::TAU, time::Duration};

use anyhow::Result;
use glam::Vec3;
use zeph_rhi::{ResidentVisibilityInstances, VisibilityInstance};

use super::FoliageWind;

#[derive(Clone, Copy)]
pub(in crate::presenter) struct Sway {
    wind: FoliageWind,
    phase: f64,
}

impl Sway {
    pub(in crate::presenter) fn new(wind: FoliageWind, id: &str) -> Self {
        let hash = id.bytes().fold(2_166_136_261_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
        });
        Self {
            wind,
            phase: f64::from(hash) / 4_294_967_296.0,
        }
    }

    pub(super) fn amplitude(self) -> Vec3 {
        self.wind.amplitude
    }

    fn offset(self, elapsed: Duration) -> Vec3 {
        let cycles = elapsed.as_secs_f64() * f64::from(self.wind.frequency) + self.phase;
        self.amplitude() * (cycles.fract() * TAU).sin() as f32
    }

    fn apply(self, instance: &mut VisibilityInstance, elapsed: Duration) {
        for (position, offset) in instance
            .center_half_size
            .iter_mut()
            .zip(self.offset(elapsed).to_array())
        {
            *position += offset;
        }
    }
}

pub(super) struct WindMotion {
    pub(super) rest: ResidentVisibilityInstances,
    pub(super) rest_revision: u64,
    slots: Vec<(usize, Sway)>,
    elapsed: Option<Duration>,
}

impl WindMotion {
    pub(super) fn new(rest: ResidentVisibilityInstances, slots: Vec<(usize, Sway)>) -> Self {
        Self {
            rest,
            rest_revision: 0,
            slots,
            elapsed: None,
        }
    }

    pub(super) fn set_camera_distance_filter(&mut self, enabled: bool) {
        self.rest.set_camera_distance_filter(enabled);
    }

    pub(super) fn elapsed(&self) -> Option<Duration> {
        self.elapsed
    }

    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub(super) fn with_runtime_slots(
        &self,
        mut slots: Vec<usize>,
    ) -> Result<ResidentVisibilityInstances> {
        slots.extend(self.slots.iter().map(|&(slot, _)| slot));
        slots.extend(self.rest.bases().iter().map(|&(slot, _)| slot));
        slots.sort_unstable();
        slots.dedup();
        self.rest.with_motion_partition(slots)
    }

    pub(super) fn replace_rest(
        &mut self,
        rest: ResidentVisibilityInstances,
        current: &mut ResidentVisibilityInstances,
        elapsed: Duration,
        relocated: impl Iterator<Item = usize>,
    ) -> Result<()> {
        *current = if self.slots.is_empty() {
            rest.clone()
        } else {
            self.sample_poses(&rest, elapsed)?
        };
        self.note_relocated_slots(relocated);
        self.rest = rest;
        self.elapsed = Some(elapsed);
        Ok(())
    }

    pub(super) fn sample(
        &mut self,
        elapsed: Duration,
        current: &mut ResidentVisibilityInstances,
    ) -> Result<()> {
        if self.slots.is_empty() || self.elapsed == Some(elapsed) {
            return Ok(());
        }
        *current = self.sample_poses(&self.rest, elapsed)?;
        self.elapsed = Some(elapsed);
        Ok(())
    }

    fn sample_poses(
        &self,
        rest: &ResidentVisibilityInstances,
        elapsed: Duration,
    ) -> Result<ResidentVisibilityInstances> {
        let poses = self
            .slots
            .iter()
            .map(|&(slot, sway)| {
                let mut pose = *rest.instance(slot);
                sway.apply(&mut pose, elapsed);
                (slot, pose.center_half_size)
            })
            .collect::<Vec<_>>();
        rest.with_pose_updates(&poses)
    }

    pub(super) fn finish_translation(
        &mut self,
        current: &mut ResidentVisibilityInstances,
    ) -> Result<()> {
        if self.slots.is_empty() {
            self.rest = self.rest.clone().into_static();
            *current = self.rest.clone();
            return Ok(());
        }
        let rest = self
            .rest
            .with_motion_partition(self.slots.iter().map(|&(slot, _)| slot))?;
        if !rest.shares_static_poses(&self.rest) {
            *current = match self.elapsed {
                Some(elapsed) => self.sample_poses(&rest, elapsed)?,
                None => rest.clone(),
            };
        }
        self.rest = rest;
        Ok(())
    }

    pub(super) fn relocate(
        &mut self,
        rest: ResidentVisibilityInstances,
        current: &mut ResidentVisibilityInstances,
        relocated: impl Iterator<Item = usize> + Clone,
    ) -> Result<()> {
        *current = self.relocated_instances(&rest, current, relocated.clone())?;
        self.note_relocated_slots(relocated);
        self.rest = rest;
        Ok(())
    }

    fn note_relocated_slots(&mut self, mut relocated: impl Iterator<Item = usize>) {
        let changed = !self.slots.is_empty()
            && relocated.any(|slot| {
                self.slots
                    .binary_search_by_key(&slot, |&(slot, _)| slot)
                    .is_ok()
            });
        self.rest_revision += u64::from(changed);
    }

    pub(super) fn relocated_instances(
        &self,
        rest: &ResidentVisibilityInstances,
        current: &ResidentVisibilityInstances,
        relocated: impl IntoIterator<Item = usize>,
    ) -> Result<ResidentVisibilityInstances> {
        if let Some(elapsed) = self.elapsed {
            let mut poses = current.as_slice().to_vec();
            for slot in relocated {
                let mut pose = rest.as_slice()[slot];
                if let Ok(index) = self.slots.binary_search_by_key(&slot, |&(slot, _)| slot) {
                    self.slots[index].1.apply(&mut pose, elapsed);
                }
                poses[slot] = pose;
            }
            rest.with_moved_instances(poses)
        } else {
            Ok(rest.clone())
        }
    }
}
