use std::{collections::VecDeque, fs::File, io::Write, path::Path, time::Instant};

use anyhow::{Context, Result};
use serde::Serialize;

const CAPACITY: usize = 36_000;

#[derive(Serialize)]
struct Interval {
    frame: u64,
    scene: usize,
    us: u64,
    input_ticks: u8,
    relative_events: u32,
    focused: bool,
}

#[derive(Default)]
pub(super) struct Log {
    frames: u64,
    discarded: u64,
    previous: Option<Instant>,
    events: u32,
    samples: VecDeque<Interval>,
}

impl Log {
    pub fn interrupt(&mut self) {
        self.previous = None;
        self.events = 0;
    }

    pub fn relative_motion(&mut self) {
        self.events = self.events.saturating_add(1);
    }

    pub fn present(&mut self, now: Instant, scene: usize, input_ticks: u8, focused: bool) {
        self.frames += 1;
        let relative_events = std::mem::take(&mut self.events);
        let Some(previous) = self.previous.replace(now) else {
            return;
        };
        if self.samples.len() == CAPACITY {
            self.samples.pop_front();
            self.discarded += 1;
        }
        self.samples.push_back(Interval {
            frame: self.frames,
            scene,
            us: now.duration_since(previous).as_micros() as u64,
            input_ticks,
            relative_events,
            focused,
        });
    }

    pub fn write(self, path: &Path, adapter: &str) -> Result<()> {
        let mut times: Vec<_> = self
            .samples
            .iter()
            .filter(|s| s.focused)
            .map(|s| s.us)
            .collect();
        times.sort_unstable();
        let pct = |n: usize| {
            times
                .get((times.len() * n).div_ceil(100).checked_sub(1)?)
                .copied()
        };
        let report = serde_json::json!({
            "adapter": adapter, "frames": self.frames, "discarded": self.discarded,
            "focused_intervals": times.len(), "p50_us": pct(50), "p95_us": pct(95), "p99_us": pct(99),
            "intervals": self.samples
        });
        File::create_new(path)
            .with_context(|| format!("creating {}", path.display()))?
            .write_all(&serde_json::to_vec(&report)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn focus_gap_and_motion_do_not_leak_into_the_next_interval() {
        let mut log = Log::default();
        let start = Instant::now();
        log.present(start, 0, 0, true);
        log.relative_motion();
        log.interrupt();
        log.present(start + Duration::from_secs(8), 1, 0, true);
        log.relative_motion();
        log.present(start + Duration::from_millis(8007), 1, 2, true);
        assert_eq!(log.samples.len(), 1);
        let sample = &log.samples[0];
        assert_eq!(
            (sample.us, sample.input_ticks, sample.relative_events),
            (7000, 2, 1)
        );
        assert_eq!(sample.frame, 3);
    }

    #[test]
    fn long_sessions_retain_recent_frames() {
        let mut log = Log::default();
        let now = Instant::now();
        for _ in 0..CAPACITY + 3 {
            log.present(now, 0, 0, true);
        }
        assert_eq!(log.discarded, 2);
        assert_eq!(log.samples.len(), CAPACITY);
        assert_eq!(log.samples[0].frame, 4);
    }
}
