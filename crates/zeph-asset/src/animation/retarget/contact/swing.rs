use glam::Vec3;

const FLEX_RADIANS_PER_CYCLE: f32 = 1000.0_f32.to_radians();
const MAX_LIFT_FRACTION: f32 = 0.06;

pub(super) struct LegTarget {
    pub position: Vec3,
    pub bend: Vec3,
    pub hip: Vec3,
    pub upper: f32,
    pub lower: f32,
    pub swing_weight: f32,
}

impl LegTarget {
    pub(super) fn flex(&self, pelvis_offset: f32) -> f32 {
        if !self.has_reach() {
            return 0.0;
        }
        let hip = self.hip + Vec3::Y * pelvis_offset;
        let distance_squared = self.position.distance_squared(hip);
        let (sum, product) = self.segment_squares();
        ((distance_squared - sum) / product).clamp(-1.0, 1.0).acos()
    }

    pub(super) fn lift_for_flex(&self, pelvis_offset: f32, flex: f32) -> f32 {
        let hip_y = self.hip.y + pelvis_offset;
        if self.swing_weight == 0.0 || self.position.y >= hip_y || !self.has_reach() {
            return 0.0;
        }
        let horizontal_squared = (self.position - self.hip).with_y(0.0).length_squared();
        let (sum, product) = self.segment_squares();
        let drop = (sum + product * flex.cos() - horizontal_squared)
            .max(0.0)
            .sqrt();
        let max_lift = MAX_LIFT_FRACTION * (self.upper + self.lower);
        let lift = (hip_y - drop - self.position.y).clamp(0.0, max_lift);
        if lift > 1e-6 {
            lift * self.swing_weight
        } else {
            0.0
        }
    }

    fn has_reach(&self) -> bool {
        self.upper > 1e-5 && self.lower > 1e-5
    }

    fn segment_squares(&self) -> (f32, f32) {
        (
            self.upper * self.upper + self.lower * self.lower,
            2.0 * self.upper * self.lower,
        )
    }
}

pub(super) fn flex_envelope(
    samples: &[f32],
    duration: f32,
    angles: impl Iterator<Item = f32>,
) -> Vec<f32> {
    let mut envelope: Vec<_> = angles.collect();
    let last = samples.len() - 1;
    let allowance = |i: usize| (samples[i + 1] - samples[i]) / duration * FLEX_RADIANS_PER_CYCLE;
    // Propagate the minimum additional flex needed in both directions around the loop.
    for i in 0..last {
        envelope[i + 1] = envelope[i + 1].max(envelope[i] - allowance(i));
    }
    envelope[0] = envelope[0].max(envelope[last]);
    for i in 0..last {
        envelope[i + 1] = envelope[i + 1].max(envelope[i] - allowance(i));
    }
    for i in (0..last).rev() {
        envelope[i] = envelope[i].max(envelope[i + 1] - allowance(i));
    }
    envelope[last] = envelope[last].max(envelope[0]);
    for i in (0..last).rev() {
        envelope[i] = envelope[i].max(envelope[i + 1] - allowance(i));
    }
    envelope
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retarget_swing_envelope_uses_actual_key_spacing_and_wraps() {
        let phases = [0.0, 0.018, 0.11, 0.22, 0.83, 0.986, 1.0];
        let input = [0.20, 2.2, 0.30, 0.50, 0.40, 0.55, 0.20];
        for duration in [0.6, 2.0] {
            let samples = phases.map(|phase| phase * duration);
            let result = flex_envelope(&samples, duration, input.into_iter());
            for (i, phase) in phases.into_iter().enumerate() {
                let expected = phases
                    .into_iter()
                    .zip(input)
                    .map(|(other, flex)| {
                        let dt = (other - phase).abs();
                        flex - FLEX_RADIANS_PER_CYCLE * dt.min(1.0 - dt)
                    })
                    .fold(f32::NEG_INFINITY, f32::max);
                assert!((result[i] - expected).abs() < 1e-5, "{phase}: {result:?}");
            }
        }
    }

    #[test]
    fn retarget_swing_excludes_collapsed_segments_and_never_raises_stance() {
        let mut target = LegTarget {
            position: Vec3::new(0.0, -0.75, 0.1),
            bend: Vec3::Z,
            hip: Vec3::ZERO,
            upper: 0.0,
            lower: 0.7,
            swing_weight: 1.0,
        };
        assert_eq!(target.flex(0.0), 0.0);
        assert_eq!(target.lift_for_flex(0.0, 1.5), 0.0);
        target.upper = 0.1;
        assert!(target.lift_for_flex(0.0, 1.5) > 0.0);
        target.swing_weight = 0.0;
        assert_eq!(target.lift_for_flex(0.0, 1.5), 0.0);
    }
}
