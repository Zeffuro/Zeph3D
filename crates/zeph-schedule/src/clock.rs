use std::num::NonZeroU32;
use std::time::Duration;

pub const FIXED_HZ: u32 = 60;
const TICK_UNITS: u128 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemTime {
    pub tick: u64,
    pub delta_seconds: f64,
    pub interpolation_alpha: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameTiming {
    pub time: SystemTime,
    pub fixed_steps: u32,
    pub pending_ticks: u128,
}

pub(crate) struct FixedClock {
    pub(crate) max_steps: NonZeroU32,
    units: u128,
    tick: u64,
}

impl Default for FixedClock {
    fn default() -> Self {
        Self {
            max_steps: NonZeroU32::new(8).unwrap(),
            units: 0,
            tick: 0,
        }
    }
}

impl FixedClock {
    pub(crate) fn accumulate(&mut self, elapsed: Duration) -> u32 {
        // Scaled nanoseconds retain the fractional nanosecond in each 60 Hz tick.
        self.units += elapsed.as_nanos() * u128::from(FIXED_HZ);
        (self.units / TICK_UNITS).min(u128::from(self.max_steps.get())) as u32
    }

    pub(crate) fn step(&mut self) -> SystemTime {
        self.units -= TICK_UNITS;
        self.tick = self
            .tick
            .checked_add(1)
            .expect("fixed tick count exhausted");
        SystemTime {
            tick: self.tick,
            delta_seconds: 1.0 / f64::from(FIXED_HZ),
            interpolation_alpha: 0.0,
        }
    }

    pub(crate) fn frame_timing(&self, fixed_steps: u32, elapsed: Duration) -> FrameTiming {
        FrameTiming {
            time: SystemTime {
                tick: self.tick,
                delta_seconds: elapsed.as_secs_f64(),
                interpolation_alpha: self.units.min(TICK_UNITS) as f64 / TICK_UNITS as f64,
            },
            fixed_steps,
            pending_ticks: self.units / TICK_UNITS,
        }
    }
}
