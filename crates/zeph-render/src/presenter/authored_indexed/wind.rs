use std::{f64::consts::TAU, time::Duration};

use anyhow::Result;
use glam::Vec3;
use zeph_rhi::ResidentVisibilityInstances;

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
}

pub(super) struct WindMotion {
    rest: ResidentVisibilityInstances,
    slots: Vec<(usize, Sway)>,
    elapsed: Option<Duration>,
}

impl WindMotion {
    pub(super) fn new(rest: ResidentVisibilityInstances, slots: Vec<(usize, Sway)>) -> Self {
        Self {
            rest,
            slots,
            elapsed: None,
        }
    }

    pub(super) fn set_camera_distance_filter(&mut self, enabled: bool) {
        self.rest.set_camera_distance_filter(enabled);
    }

    pub(super) fn sample(
        &mut self,
        elapsed: Duration,
        current: &mut ResidentVisibilityInstances,
    ) -> Result<()> {
        if self.elapsed == Some(elapsed) {
            return Ok(());
        }
        let mut poses = self.rest.as_slice().to_vec();
        for &(slot, sway) in &self.slots {
            for (position, offset) in poses[slot]
                .center_half_size
                .iter_mut()
                .zip(sway.offset(elapsed).to_array())
            {
                *position += offset;
            }
        }
        *current = self.rest.with_moved_instances(poses)?;
        self.elapsed = Some(elapsed);
        Ok(())
    }
}
