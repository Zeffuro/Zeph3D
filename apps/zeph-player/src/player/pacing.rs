use std::time::Instant;

use zeph_render::settings::FrameLimit;

#[derive(Default)]
pub(super) struct Pacer {
    deadline: Option<Instant>,
}

impl Pacer {
    pub(super) fn ready(&self, now: Instant) -> bool {
        self.deadline.is_none_or(|deadline| deadline <= now)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(super) fn schedule(&mut self, started: Instant, limit: FrameLimit) {
        self.deadline = limit.interval().map(|interval| started + interval);
    }

    pub(super) fn clear(&mut self) {
        self.deadline = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pacing_blocks_early_redraws_and_restarts_from_the_actual_frame_start() {
        let start = Instant::now();
        let interval = FrameLimit::Fps60.interval().unwrap();
        let mut pacer = Pacer::default();
        assert!(pacer.ready(start));
        pacer.schedule(start, FrameLimit::Fps60);
        assert!(!pacer.ready(start + interval - Duration::from_nanos(1)));
        assert!(pacer.ready(start + interval));
        let late = start + 3 * interval;
        pacer.schedule(late, FrameLimit::Fps60);
        assert_eq!(pacer.deadline(), Some(late + interval));
        pacer.schedule(late, FrameLimit::Unlimited);
        assert_eq!(pacer.deadline(), None);
    }
}
