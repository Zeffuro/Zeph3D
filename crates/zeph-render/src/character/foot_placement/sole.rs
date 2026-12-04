use std::collections::HashSet;

use glam::Vec3;
use zeph_asset::{SkinAsset, SkinPose};

use super::in_branch;

const MAX_SAMPLES: usize = 256;
const BINS_PER_AXIS: usize = 4;
const BIN_COUNT: usize = BINS_PER_AXIS * BINS_PER_AXIS;

struct WeightedPoint {
    position: Vec3,
    joints: [u16; 4],
    weights: [f32; 4],
}

pub(super) struct FootSole {
    samples: Vec<WeightedPoint>,
    fallback_offset: f32,
    ends: [Option<usize>; 4],
}

impl FootSole {
    pub(super) fn new(skin: &SkinAsset, ankle: usize, rest_ankle: Vec3, length: f32) -> Self {
        let foot_joints: Vec<_> = (0..skin.joints().len())
            .map(|joint| in_branch(skin, joint, ankle))
            .collect();
        let mut indexed = vec![false; skin.vertices().len()];
        for &index in skin.indices() {
            indexed[index as usize] = true;
        }
        let mut seen = HashSet::new();
        let mut samples = Vec::new();
        for (index, vertex) in skin.vertices().iter().enumerate() {
            if !indexed[index] {
                continue;
            }
            let total = vertex.weights.iter().sum::<f32>();
            let foot = vertex
                .joints
                .iter()
                .zip(vertex.weights)
                .filter(|&(&joint, weight)| weight > 0.0 && foot_joints[usize::from(joint)])
                .map(|(_, weight)| weight)
                .sum::<f32>();
            if foot < total * 0.5
                || !seen.insert((
                    vertex.vertex.position.map(f32::to_bits),
                    vertex.joints,
                    vertex.weights.map(f32::to_bits),
                ))
            {
                continue;
            }
            samples.push(WeightedPoint {
                position: vertex.vertex.position.into(),
                joints: vertex.joints,
                weights: vertex.weights.map(|weight| weight / total),
            });
        }
        let samples = limit_samples(samples);
        let ends = footprint_ends(&samples, rest_ankle, length * 0.06);
        Self {
            samples,
            fallback_offset: length * 0.08,
            ends,
        }
    }

    pub(super) fn ends(&self) -> impl Iterator<Item = usize> {
        self.ends.into_iter().flatten()
    }

    pub(super) fn point(&self, pose: &SkinPose, index: usize) -> Vec3 {
        self.samples[index].posed(pose)
    }

    pub(super) fn points<'a>(&'a self, pose: &'a SkinPose) -> impl Iterator<Item = Vec3> + 'a {
        self.samples.iter().map(|sample| sample.posed(pose))
    }

    pub(super) fn uses_branch(&self, skin: &SkinAsset, joint: usize) -> bool {
        self.samples.iter().any(|sample| {
            sample
                .joints
                .into_iter()
                .zip(sample.weights)
                .any(|(index, weight)| weight > 0.0 && in_branch(skin, usize::from(index), joint))
        })
    }

    pub(super) fn lowest_projections<const N: usize>(
        &self,
        pose: &SkinPose,
        ankle: Vec3,
        normals: [Vec3; N],
    ) -> [f32; N] {
        if self.samples.is_empty() {
            return normals.map(|normal| -self.fallback_offset * normal.y);
        }
        let mut minima = [f32::INFINITY; N];
        for sample in &self.samples {
            let point = sample.posed(pose);
            for (minimum, normal) in minima.iter_mut().zip(normals) {
                *minimum = minimum.min(normal.dot(point - ankle));
            }
        }
        minima
    }
}

impl WeightedPoint {
    fn posed(&self, pose: &SkinPose) -> Vec3 {
        let mut point = Vec3::ZERO;
        for (joint, weight) in self.joints.into_iter().zip(self.weights) {
            if weight > 0.0 {
                point +=
                    pose.palette()[usize::from(joint)].transform_point3(self.position) * weight;
            }
        }
        point
    }
}

fn footprint_ends(samples: &[WeightedPoint], ankle: Vec3, sole_band: f32) -> [Option<usize>; 4] {
    let horizontal = |sample: &WeightedPoint| (sample.position - ankle).with_y(0.0);
    let Some(axis) = samples
        .iter()
        .map(horizontal)
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .and_then(Vec3::try_normalize)
    else {
        return [None; 4];
    };
    let floor = samples
        .iter()
        .map(|sample| sample.position.y)
        .fold(f32::INFINITY, f32::min);
    let best = |direction: Vec3, low: bool| {
        samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| !low || sample.position.y <= floor + sole_band)
            .max_by(|(_, a), (_, b)| {
                direction
                    .dot(horizontal(a))
                    .total_cmp(&direction.dot(horizontal(b)))
                    .then_with(|| b.position.y.total_cmp(&a.position.y))
            })
            .map(|(index, _)| index)
    };
    let mut ends = [
        best(axis, true),
        best(-axis, true),
        best(axis, false),
        best(-axis, false),
    ];
    for i in 1..ends.len() {
        if ends[..i].contains(&ends[i]) {
            ends[i] = None;
        }
    }
    ends
}

fn limit_samples(mut samples: Vec<WeightedPoint>) -> Vec<WeightedPoint> {
    if samples.len() <= MAX_SAMPLES {
        return samples;
    }
    let (min, max) = samples.iter().fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(min, max), sample| (min.min(sample.position), max.max(sample.position)),
    );
    let size = (max - min).max(Vec3::splat(f32::EPSILON));
    let bin =
        |coordinate: f32| ((coordinate * BINS_PER_AXIS as f32) as usize).min(BINS_PER_AXIS - 1);
    samples.sort_by(|a, b| a.position.y.total_cmp(&b.position.y));
    let mut counts = [0; BIN_COUNT];
    let mut covered = Vec::with_capacity(MAX_SAMPLES);
    let mut extra = Vec::with_capacity(MAX_SAMPLES);
    for sample in samples {
        let factors = (sample.position - min) / size;
        let count = &mut counts[bin(factors.z) * BINS_PER_AXIS + bin(factors.x)];
        if *count < MAX_SAMPLES / BIN_COUNT {
            *count += 1;
            covered.push(sample);
        } else if extra.len() < MAX_SAMPLES {
            extra.push(sample);
        }
    }
    covered.extend(extra.into_iter().take(MAX_SAMPLES - covered.len()));
    covered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(position: Vec3) -> WeightedPoint {
        WeightedPoint {
            position,
            joints: [0; 4],
            weights: [1.0, 0.0, 0.0, 0.0],
        }
    }

    #[test]
    fn dense_sole_sampling_keeps_the_toe_when_the_heel_meets_the_budget() {
        let mut samples: Vec<_> = (0..512)
            .map(|index| point(Vec3::new(index as f32 * 0.0001, 0.0, -0.10)))
            .collect();
        let toe = Vec3::new(0.04, 0.0, 0.15);
        samples.push(point(toe));
        let retained = limit_samples(samples);
        assert_eq!(retained.len(), MAX_SAMPLES);
        assert!(retained.iter().any(|sample| sample.position == toe));
    }

    #[test]
    fn raised_boot_tip_and_low_toe_both_provide_tread_probes() {
        let points = [
            point(Vec3::new(0.0, 0.0, -0.07)),
            point(Vec3::new(0.0, 0.0, 0.20)),
            point(Vec3::new(0.0, 0.03, 0.24)),
        ];
        assert_eq!(
            footprint_ends(&points, Vec3::Y * 0.12, 0.02),
            [Some(1), Some(0), Some(2), None]
        );
    }
}
