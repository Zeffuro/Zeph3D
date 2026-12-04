use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result, ensure};
use glam::{DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{
    AnimationClip, JointKeyframe, SkeletonJoint, SkinAsset, differs_from_rest, relevant_joints,
    resolve_joint, rest_pose, sample_track,
};
use crate::{MAX_FILE_BYTES, SkinPose};

mod swing;

const EASE_PHASE: f32 = 0.075;
const MAX_BOOT_VERTICES: usize = 16_384;
const MAX_POSE_WORK: usize = 8_000_000;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RetargetGroundContact {
    pub pelvis: String,
    pub left: RetargetFootContact,
    pub right: RetargetFootContact,
    pub actor_travel_xz: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RetargetFootContact {
    pub ankle: String,
    pub stance: [f32; 2],
}

#[derive(Clone, Copy)]
struct Stance {
    start: f32,
    length: f32,
}

impl Stance {
    fn new([start, end]: [f32; 2]) -> Result<Self> {
        let length = (end - start).rem_euclid(1.0);
        ensure!(
            (0.0..1.0).contains(&start)
                && (0.0..=1.0).contains(&end)
                && length > 0.0
                && length < 1.0,
            "Ground Contact needs distinct stance phases and a nonzero swing"
        );
        Ok(Self { start, length })
    }

    fn ease(self) -> f32 {
        EASE_PHASE.min(0.5 * (1.0 - self.length))
    }

    fn unwrap(self, phase: f32) -> f32 {
        let center = self.start + 0.5 * self.length;
        phase - (phase - center).round()
    }

    fn weight(self, phase: f32) -> f32 {
        let phase = self.unwrap(phase);
        let distance = (self.start - phase).max(phase - (self.start + self.length));
        let t = (1.0 - distance / self.ease()).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn swing_arch(self, phase: f32) -> f32 {
        let elapsed = (phase - self.start).rem_euclid(1.0) - self.length;
        let swing = (elapsed / (1.0 - self.length)).clamp(0.0, 1.0);
        (std::f32::consts::PI * swing).sin().powi(2)
    }

    fn knots(self) -> [f32; 4] {
        let end = self.start + self.length;
        [
            (self.start - self.ease()).rem_euclid(1.0),
            self.start,
            end.rem_euclid(1.0),
            (end + self.ease()).rem_euclid(1.0),
        ]
    }
}

struct Foot {
    chain: [usize; 3],
    stance: Stance,
    vertices: Vec<usize>,
    sole: Vec<usize>,
    length: f32,
    rest_bend: Vec3,
}

struct FootSample {
    low: f32,
    center: Vec3,
}

pub(super) struct ContactBake {
    pelvis: usize,
    feet: [Foot; 2],
    travel: Vec3,
    floor: f32,
}

struct ContactFrame {
    down: f32,
    legs: [swing::LegTarget; 2],
}

struct ContactSamples {
    times: Vec<f32>,
    frames: Vec<ContactFrame>,
    anchors: [Vec3; 2],
}

impl ContactBake {
    pub(super) fn new(skin: &SkinAsset, settings: &RetargetGroundContact) -> Result<Self> {
        let pelvis = resolve_joint(skin, "Ground Contact pelvis", &settings.pelvis)?;
        let mut pose = SkinPose::with_capacity(skin.joints.len());
        skin.build_pose(&mut pose, |_, rest| rest)?;
        let left = build_foot(skin, &pose, pelvis, &settings.left, "Left")?;
        let right = build_foot(skin, &pose, pelvis, &settings.right, "Right")?;
        ensure!(
            !in_branch(&skin.joints, left.chain[0], right.chain[0])
                && !in_branch(&skin.joints, right.chain[0], left.chain[0]),
            "Ground Contact ankles must belong to separate legs"
        );
        let [x, z] = settings.actor_travel_xz;
        let travel = Vec3::new(x, 0.0, z);
        ensure!(
            travel.is_finite() && travel.length() <= 4.0 * left.length.min(right.length),
            "Ground Contact actor travel exceeds the supported range for these legs"
        );
        let order = relevant_joints(&skin.joints, |index| {
            left.chain.contains(&index) || right.chain.contains(&index)
        });
        rest_pose(skin, &order, None, "Ground Contact target")?;
        let floor = left
            .sample(skin, &pose)?
            .low
            .min(right.sample(skin, &pose)?.low);
        Ok(Self {
            pelvis,
            feet: [left, right],
            travel,
            floor,
        })
    }

    fn indices(&self) -> [usize; 7] {
        let [left, right] = &self.feet;
        let [lh, lk, la] = left.chain;
        let [rh, rk, ra] = right.chain;
        [self.pelvis, lh, lk, la, rh, rk, ra]
    }

    pub(super) fn writes(&self, index: usize) -> bool {
        index == self.pelvis || self.feet.iter().any(|foot| foot.chain.contains(&index))
    }

    pub(super) fn apply(
        &self,
        skin: &SkinAsset,
        clip: &mut AnimationClip,
        times: &BTreeSet<u32>,
        track_count: usize,
    ) -> Result<()> {
        let mut times = times.clone();
        for foot in &self.feet {
            for phase in foot.stance.knots() {
                times.insert((phase * clip.duration).to_bits());
            }
        }
        ensure!(
            times.len() <= super::MAX_SAMPLES
                && times.len() * track_count <= MAX_FILE_BYTES / size_of::<JointKeyframe>(),
            "Ground Contact exceeds the bake sample limit"
        );
        let sample_work = skin.joints.len()
            + self
                .feet
                .iter()
                .map(|foot| foot.vertices.len())
                .sum::<usize>();
        let total_work = times.len() * sample_work;
        ensure!(
            4 * total_work <= MAX_POSE_WORK,
            "Ground Contact clip and foot mesh exceed the bake work limit"
        );
        let mut pose = SkinPose::with_capacity(skin.joints.len());
        let indices = self.indices();
        self.check_loop(skin, clip, &mut pose, indices)?;
        let anchors = self.anchors(skin, clip, &times, &mut pose)?;
        let times: Vec<_> = times.into_iter().map(f32::from_bits).collect();
        let mut frames = Vec::with_capacity(times.len());
        for &time in &times {
            let phase = time / clip.duration;
            Self::sample_pose(skin, clip, time, &mut pose)?;
            frames.push(self.targets(skin, &pose, phase, anchors).with_context(|| {
                format!("Ground Contact failed at {:.1}% of the clip", 100.0 * phase)
            })?);
        }
        let samples = ContactSamples {
            times,
            frames,
            anchors,
        };
        let mut lifts = vec![[0.0; 2]; samples.times.len()];
        let shaped = if 6 * total_work <= MAX_POSE_WORK {
            for side in 0..self.feet.len() {
                let angles = samples
                    .frames
                    .iter()
                    .map(|frame| frame.legs[side].flex(frame.down));
                let envelope = swing::flex_envelope(&samples.times, clip.duration, angles);
                for ((frame, row), flex) in samples.frames.iter().zip(&mut lifts).zip(envelope) {
                    row[side] = frame.legs[side].lift_for_flex(frame.down, flex);
                }
            }
            lifts.iter().any(|lift| *lift != [0.0; 2])
        } else {
            false
        };
        let mut tracks = self.corrected_tracks(skin, clip, &mut pose, &samples, &lifts);
        if shaped && tracks.is_err() {
            // Knee-weighted boot vertices can move down even as the ankle moves up.
            lifts.fill([0.0; 2]);
            tracks = self.corrected_tracks(skin, clip, &mut pose, &samples, &lifts);
        }
        for (index, track) in indices.into_iter().zip(tracks?) {
            if let Some(track) = track {
                clip.tracks[index] = track;
            }
        }
        Ok(())
    }

    fn corrected_tracks(
        &self,
        skin: &SkinAsset,
        clip: &AnimationClip,
        pose: &mut SkinPose,
        samples: &ContactSamples,
        lifts: &[[f32; 2]],
    ) -> Result<[Option<Vec<JointKeyframe>>; 7]> {
        let indices = self.indices();
        let mut tracks = indices.map(|_| Vec::<JointKeyframe>::with_capacity(samples.times.len()));
        let mut changed = [false; 7];
        for ((&time, frame), lift) in samples.times.iter().zip(&samples.frames).zip(lifts) {
            let phase = time / clip.duration;
            Self::sample_pose(skin, clip, time, pose)?;
            self.correct(skin, pose, frame, *lift)
                .and_then(|()| self.check_contacts(skin, pose, phase, samples.anchors))
                .with_context(|| {
                    format!("Ground Contact failed at {:.1}% of the clip", 100.0 * phase)
                })?;
            for (slot, (index, track)) in indices.into_iter().zip(&mut tracks).enumerate() {
                let joint = skin.joints[index];
                let source = sample_track(&clip.tracks[index], time, joint.rest);
                let world = pose.model_transform(index);
                let local = joint.parent.map_or(world, |parent| {
                    pose.model_transform(usize::from(parent)).inverse() * world
                });
                let (_, rotation, position) = local.to_scale_rotation_translation();
                let mut transform = source;
                let mut rotation = rotation.as_quat().normalize();
                if let Some(previous) = track.last()
                    && Quat::from_array(previous.transform.rotation).dot(rotation) < 0.0
                {
                    rotation = -rotation;
                }
                transform.rotation = rotation.to_array();
                if index == self.pelvis {
                    transform.translation = position.as_vec3().to_array();
                }
                changed[slot] |= differs_from_rest(transform, source);
                track.push(JointKeyframe { time, transform });
            }
        }
        let corrected = std::array::from_fn(|i| changed[i].then(|| std::mem::take(&mut tracks[i])));
        let mut overrides = vec![None; skin.joints.len()];
        for (index, track) in indices.into_iter().zip(&corrected) {
            overrides[index] = track.as_deref();
        }
        for &[start, end] in samples.times.as_slice().array_windows() {
            let time = start + (end - start) * 0.5;
            skin.build_pose(pose, |index, rest| {
                sample_track(overrides[index].unwrap_or(&clip.tracks[index]), time, rest)
            })?;
            self.check_contacts(skin, pose, time / clip.duration, samples.anchors)
                .with_context(|| {
                    format!(
                        "Ground Contact cannot be maintained between keys near {:.1}% of the clip",
                        100.0 * time / clip.duration
                    )
                })?;
        }
        Ok(corrected)
    }

    fn sample_pose(
        skin: &SkinAsset,
        clip: &AnimationClip,
        time: f32,
        pose: &mut SkinPose,
    ) -> Result<()> {
        skin.build_pose(pose, |index, rest| {
            sample_track(&clip.tracks[index], time, rest)
        })
    }

    fn check_loop(
        &self,
        skin: &SkinAsset,
        clip: &AnimationClip,
        pose: &mut SkinPose,
        indices: [usize; 7],
    ) -> Result<()> {
        Self::sample_pose(skin, clip, 0.0, pose)?;
        let first = indices.map(|index| pose.model_transform(index));
        let mut boot_start = [Vec::new(), Vec::new()];
        for (foot, original) in self.feet.iter().zip(&mut boot_start) {
            original.reserve(foot.vertices.len());
            for &index in &foot.vertices {
                original.push(point(skin, pose, index)?);
            }
        }
        Self::sample_pose(skin, clip, clip.duration, pose)?;
        let tolerance = 0.002 * self.feet[0].length.min(self.feet[1].length);
        for (index, first) in indices.into_iter().zip(first) {
            let (_, a, p) = first.to_scale_rotation_translation();
            let (_, b, q) = pose.model_transform(index).to_scale_rotation_translation();
            ensure!(
                p.distance(q) <= f64::from(tolerance) && a.angle_between(b) <= 0.01,
                "Ground Contact needs a looping in-place clip at joint {:?}",
                skin.joint_name(index).unwrap_or("unnamed")
            );
        }
        for (foot, original) in self.feet.iter().zip(boot_start) {
            for (&index, original) in foot.vertices.iter().zip(original) {
                ensure!(
                    point(skin, pose, index)?.distance(original) <= tolerance,
                    "Ground Contact needs looping weighted boot geometry"
                );
            }
        }
        Ok(())
    }

    fn anchors(
        &self,
        skin: &SkinAsset,
        clip: &AnimationClip,
        times: &BTreeSet<u32>,
        pose: &mut SkinPose,
    ) -> Result<[Vec3; 2]> {
        let mut sums = [DVec3::ZERO; 2];
        let mut counts = [0; 2];
        for time in times.iter().copied().map(f32::from_bits) {
            if time == clip.duration {
                break;
            }
            let phase = time / clip.duration;
            let planted = self
                .feet
                .each_ref()
                .map(|foot| foot.stance.weight(phase) == 1.0);
            if planted == [false; 2] {
                continue;
            }
            Self::sample_pose(skin, clip, time, pose)?;
            for (slot, foot) in self.feet.iter().enumerate() {
                if planted[slot] {
                    let center = foot.sample(skin, pose)?.center;
                    sums[slot] += (center + self.travel * foot.stance.unwrap(phase)).as_dvec3();
                    counts[slot] += 1;
                }
            }
        }
        ensure!(
            counts.into_iter().all(|count| count >= 2),
            "Ground Contact stance is too short to sample"
        );
        Ok(std::array::from_fn(|i| {
            (sums[i] / f64::from(counts[i])).as_vec3()
        }))
    }

    fn targets(
        &self,
        skin: &SkinAsset,
        pose: &SkinPose,
        phase: f32,
        anchors: [Vec3; 2],
    ) -> Result<ContactFrame> {
        let mut down = 0.0_f32;
        let mut leg_target = |foot: &Foot, anchor: Vec3| -> Result<swing::LegTarget> {
            let [hip, knee, ankle] = foot
                .chain
                .map(|joint| pose.model_transform(joint).w_axis.truncate().as_vec3());
            let sample = foot.sample(skin, pose)?;
            let weight = foot.stance.weight(phase);
            let anchor = anchor - self.travel * foot.stance.unwrap(phase);
            let clearance = foot.length * 0.0053;
            let swing = (sample.low - self.floor)
                .max(clearance + foot.length * 0.06 * foot.stance.swing_arch(phase));
            let shift = (anchor - sample.center).with_y(0.0) * weight;
            let height = self.floor + clearance + (swing - clearance) * (1.0 - weight);
            let target = ankle + shift + Vec3::Y * (height - sample.low);
            let upper = hip.distance(knee);
            let lower = knee.distance(ankle);
            let reach = upper + lower;
            let goal = target - hip;
            let vertical_reach = ((reach * 0.997).powi(2) - goal.with_y(0.0).length_squared())
                .max(0.0)
                .sqrt();
            if target.distance_squared(ankle) > 1e-12 {
                down = down.min(goal.y + vertical_reach);
            }
            let bend = knee_bend(hip, knee, ankle);
            let threshold = (foot.length * 0.015).powi(2);
            let bend = if bend.length_squared() > threshold {
                bend
            } else if foot.rest_bend.length_squared() > threshold {
                foot.rest_bend
            } else {
                self.travel.try_normalize().unwrap_or(Vec3::Z)
            };
            Ok(swing::LegTarget {
                position: target,
                bend,
                hip,
                upper,
                lower,
                swing_weight: 1.0 - weight,
            })
        };
        let [left, right] = &self.feet;
        let legs = [
            leg_target(left, anchors[0])?,
            leg_target(right, anchors[1])?,
        ];
        ensure!(
            down >= -0.18 * self.feet[0].length.min(self.feet[1].length),
            "stance needs more pelvis movement than the legs allow"
        );
        Ok(ContactFrame { down, legs })
    }

    fn correct(
        &self,
        skin: &SkinAsset,
        pose: &mut SkinPose,
        frame: &ContactFrame,
        lifts: [f32; 2],
    ) -> Result<()> {
        skin.translate_pose_joint(pose, self.pelvis, Vec3::Y * frame.down)?;
        for ((foot, target), lift) in self.feet.iter().zip(&frame.legs).zip(lifts) {
            let ankle = pose
                .model_transform(foot.chain[2])
                .w_axis
                .truncate()
                .as_vec3();
            let position = target.position + Vec3::Y * lift;
            if position.distance_squared(ankle) > 1e-12 {
                skin.apply_leg_ik(pose, foot.chain, position, target.bend, Vec3::Y, 1.0)?;
            }
        }
        Ok(())
    }

    fn check_contacts(
        &self,
        skin: &SkinAsset,
        pose: &SkinPose,
        phase: f32,
        anchors: [Vec3; 2],
    ) -> Result<()> {
        for (foot, anchor) in self.feet.iter().zip(anchors) {
            let sample = foot.sample(skin, pose)?;
            let tolerance = 0.012 * foot.length;
            let drift =
                (sample.center + self.travel * foot.stance.unwrap(phase) - anchor).with_y(0.0);
            ensure!(
                sample.low >= self.floor - tolerance
                    && (foot.stance.weight(phase) < 1.0 || drift.length() <= tolerance),
                "a weighted sole cannot reach its Ground Contact target"
            );
        }
        Ok(())
    }
}

impl Foot {
    fn sample(&self, skin: &SkinAsset, pose: &SkinPose) -> Result<FootSample> {
        let mut low = f32::INFINITY;
        for &index in &self.vertices {
            low = low.min(point(skin, pose, index)?.y);
        }
        let mut center = DVec3::ZERO;
        for &index in &self.sole {
            center += point(skin, pose, index)?.as_dvec3();
        }
        let center = (center / self.sole.len() as f64).as_vec3();
        Ok(FootSample { low, center })
    }
}

fn build_foot(
    skin: &SkinAsset,
    pose: &SkinPose,
    pelvis: usize,
    settings: &RetargetFootContact,
    side: &str,
) -> Result<Foot> {
    let ankle = resolve_joint(skin, side, &settings.ankle)?;
    let parent = |index: usize| skin.joints[index].parent.map(usize::from);
    let knee = parent(ankle).with_context(|| format!("{side} ankle needs a knee parent"))?;
    let hip = parent(knee).with_context(|| format!("{side} knee needs a hip parent"))?;
    ensure!(
        hip != pelvis && in_branch(&skin.joints, hip, pelvis),
        "{side} hip must descend from the Ground Contact pelvis"
    );
    let chain = [hip, knee, ankle];
    let [hp, kp, ap] = chain.map(|joint| pose.model_transform(joint).w_axis.truncate().as_vec3());
    let upper = hp.distance(kp);
    let lower = kp.distance(ap);
    let length = upper + lower;
    ensure!(
        length.is_finite() && upper > 1e-5 && lower > 1e-5,
        "{side} leg needs two nonzero segments"
    );
    let stance =
        Stance::new(settings.stance).with_context(|| format!("{side} stance is invalid"))?;
    let branch: Vec<_> = (0..skin.joints.len())
        .map(|i| in_branch(&skin.joints, i, ankle))
        .collect();
    let mut indexed = vec![false; skin.vertices.len()];
    for &index in &skin.indices {
        indexed[index as usize] = true;
    }
    let mut seen = HashSet::new();
    let mut vertices = Vec::new();
    let mut lows = Vec::new();
    for (index, vertex) in skin.vertices.iter().enumerate() {
        if !indexed[index] {
            continue;
        }
        let weighted: f32 = vertex
            .joints
            .iter()
            .zip(vertex.weights)
            .filter(|&(&joint, weight)| weight > 0.0 && branch[usize::from(joint)])
            .map(|(_, weight)| weight)
            .sum();
        if weighted < 0.5 * vertex.weights.iter().sum::<f32>()
            || !seen.insert((
                vertex.vertex.position.map(f32::to_bits),
                vertex.joints,
                vertex.weights.map(f32::to_bits),
            ))
        {
            continue;
        }
        ensure!(
            vertices.len() < MAX_BOOT_VERTICES,
            "{side} Ground Contact foot mesh exceeds the vertex limit"
        );
        vertices.push(index);
        lows.push(point(skin, pose, index)?.y);
    }
    ensure!(
        !vertices.is_empty(),
        "{side} Ground Contact ankle needs weighted mesh vertices"
    );
    let threshold = lows.iter().copied().fold(f32::INFINITY, f32::min) + 0.04 * length;
    let sole = vertices
        .iter()
        .copied()
        .zip(lows)
        .filter_map(|(index, y)| (y <= threshold).then_some(index))
        .collect();
    Ok(Foot {
        chain,
        stance,
        vertices,
        sole,
        length,
        rest_bend: knee_bend(hp, kp, ap),
    })
}

fn point(skin: &SkinAsset, pose: &SkinPose, index: usize) -> Result<Vec3> {
    let vertex = &skin.vertices[index];
    let mut point = Vec3::ZERO;
    let normalize = vertex.weights.iter().sum::<f32>().recip();
    for (joint, weight) in vertex.joints.into_iter().zip(vertex.weights) {
        if weight > 0.0 {
            point += pose.palette()[usize::from(joint)]
                .transform_point3(vertex.vertex.position.into())
                * (weight * normalize);
        }
    }
    ensure!(
        point.is_finite(),
        "Ground Contact skinned position is non-finite"
    );
    Ok(point)
}

fn in_branch(joints: &[SkeletonJoint], joint: usize, root: usize) -> bool {
    std::iter::successors(Some(joint), |&index| joints[index].parent.map(usize::from))
        .any(|index| index == root)
}

fn knee_bend(hip: Vec3, knee: Vec3, ankle: Vec3) -> Vec3 {
    let axis = (ankle - hip).normalize_or_zero();
    let upper = knee - hip;
    upper - axis * upper.dot(axis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retarget_ground_contact_long_stance_releases_at_the_swing_midpoint() {
        let stance = Stance::new([0.06, 0.0]).unwrap();
        for phase in [0.02999, 0.03, 0.03001] {
            assert!(stance.weight(phase) < 0.00001);
        }
        assert_eq!(stance.weight(0.0), stance.weight(1.0));
        assert!(Stance::new([0.0, 1.0]).is_err());
        assert!(Stance::new([f32::EPSILON / 10.0, 0.0]).is_err());
    }
}
