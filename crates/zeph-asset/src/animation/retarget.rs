use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};
use glam::{DQuat, DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{
    AnimationClip, JointKeyframe, JointTransform, SkeletonJoint, SkinAsset, pose::sample_track,
    valid_clip_name, validate_transform_ranges,
};
use crate::MAX_FILE_BYTES;

mod contact;
mod profile;

use contact::ContactBake;
pub use contact::{RetargetFootContact, RetargetGroundContact};
pub use profile::RetargetProfile;

const SAMPLE_RATE: f64 = 60.0;
const MAX_SAMPLES: usize = 36_001;
const SCALE_TOLERANCE: f32 = 0.0001;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetargetClipRecipe {
    pub source_clip: String,
    pub name: String,
    pub joints: Vec<RetargetJointMapping>,
    #[serde(default)]
    pub translation: Option<RetargetTranslation>,
    /// Rotates the donor's model-space motion around +Y into the target frame.
    #[serde(default)]
    pub alignment_yaw_degrees: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground_contact: Option<RetargetGroundContact>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetargetJointMapping {
    pub source: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetargetTranslation {
    pub source: String,
    pub target: String,
    pub scale: f32,
}

impl SkinAsset {
    pub fn retarget_clip(
        &self,
        donor: &Self,
        recipe: &RetargetClipRecipe,
    ) -> Result<AnimationClip> {
        ensure!(
            valid_clip_name(&recipe.name),
            "Enter a valid output clip name"
        );
        ensure!(
            valid_clip_name(&recipe.source_clip),
            "Enter the donor clip name"
        );
        ensure!(
            recipe.alignment_yaw_degrees.is_finite(),
            "Retarget alignment yaw must be finite"
        );
        ensure!(
            !recipe.joints.is_empty(),
            "Map at least one joint to retarget"
        );
        ensure!(
            recipe.joints.len() <= self.joints.len().min(donor.joints.len()),
            "Retarget joint map contains more entries than available joints"
        );
        let source_clip = unique_index(
            (0..donor.clips.len())
                .filter(|&index| donor.clip_name(index) == Some(recipe.source_clip.as_str())),
            "Donor clip",
            &recipe.source_clip,
        )?;
        let source_clip = &donor.clips[source_clip];

        let mut donor_used = vec![false; donor.joints.len()];
        let mut target_sources = vec![None; self.joints.len()];
        for mapping in &recipe.joints {
            let source = resolve_joint(donor, "Donor", &mapping.source)?;
            let target = resolve_joint(self, "Target", &mapping.target)?;
            ensure!(
                !donor_used[source],
                "Donor joint {:?} is mapped more than once",
                mapping.source
            );
            ensure!(
                target_sources[target].is_none(),
                "Target joint {:?} is mapped more than once",
                mapping.target
            );
            donor_used[source] = true;
            target_sources[target] = Some(source);
        }
        let translation = recipe
            .translation
            .as_ref()
            .map(|settings| {
                ensure!(
                    settings.scale.is_finite() && settings.scale > 0.0,
                    "Retarget translation scale must be finite and positive"
                );
                let source = resolve_joint(donor, "Donor", &settings.source)?;
                let target = resolve_joint(self, "Target", &settings.target)?;
                Ok((source, target, f64::from(settings.scale)))
            })
            .transpose()?;
        let donor_order = relevant_joints(&donor.joints, |index| {
            donor_used[index] || translation.is_some_and(|(source, _, _)| index == source)
        });
        let writes_track = |index: usize| {
            target_sources[index].is_some()
                || translation.is_some_and(|(_, target, _)| index == target)
        };
        let target_order = relevant_joints(&self.joints, writes_track);
        let contact = recipe
            .ground_contact
            .as_ref()
            .map(|settings| ContactBake::new(self, settings))
            .transpose()?;
        let track_count = (0..self.joints.len())
            .filter(|&index| {
                writes_track(index) || contact.as_ref().is_some_and(|bake| bake.writes(index))
            })
            .count();
        let donor_rest = rest_pose(donor, &donor_order, Some(source_clip), "Donor")?;
        let target_rest = rest_pose(self, &target_order, None, "Target")?;
        let times = sample_times(source_clip, &donor_order, track_count)?;
        let yaw = f64::from(recipe.alignment_yaw_degrees)
            .rem_euclid(360.0)
            .to_radians();
        let alignment = DQuat::from_rotation_y(yaw);
        let mut donor_pose = donor_rest.clone();
        let mut target_pose = target_rest.clone();
        let mut tracks: Vec<Vec<JointKeyframe>> = vec![Vec::new(); self.joints.len()];
        let mut moved = vec![false; self.joints.len()];
        for index in target_order
            .iter()
            .copied()
            .filter(|&index| writes_track(index))
        {
            tracks[index].reserve_exact(times.len());
        }
        for time in times.iter().copied().map(f32::from_bits) {
            for &index in &donor_order {
                let joint = donor.joints[index];
                let mut local = sample_track(&source_clip.tracks[index], time, joint.rest);
                local.scale = joint.rest.scale;
                donor_pose[index] = parent_pose(&donor_pose, joint).compose(local);
            }
            for &index in &target_order {
                let joint = self.joints[index];
                let parent = parent_pose(&target_pose, joint);
                let mut local = joint.rest;
                if let Some(source) = target_sources[index] {
                    // Transfer the donor's model-space rotation change, then remove the animated target parent.
                    let delta =
                        donor_pose[source].rotation * donor_rest[source].rotation.conjugate();
                    let aligned = alignment * delta * alignment.conjugate();
                    let rotation =
                        parent.rotation.conjugate() * aligned * target_rest[index].rotation;
                    let mut rotation = rotation.as_quat().normalize();
                    if let Some(previous) = tracks[index].last()
                        && Quat::from_array(previous.transform.rotation).dot(rotation) < 0.0
                    {
                        rotation = -rotation;
                    }
                    local.rotation = rotation.to_array();
                }
                if let Some((source, target, scale)) = translation
                    && index == target
                {
                    let displacement = donor_pose[source].position - donor_rest[source].position;
                    let model_offset = (alignment * displacement) * scale;
                    let local_offset = parent.rotation.conjugate() * model_offset / parent.scale;
                    let position = (Vec3::from_array(joint.rest.translation).as_dvec3()
                        + local_offset)
                        .as_vec3();
                    ensure!(
                        position.is_finite(),
                        "Retargeted translation exceeds finite coordinates"
                    );
                    local.translation = position.to_array();
                }
                target_pose[index] = parent.compose(local);
                if writes_track(index) {
                    moved[index] |= differs_from_rest(local, joint.rest);
                    tracks[index].push(JointKeyframe {
                        time,
                        transform: local,
                    });
                }
            }
        }
        ensure!(
            moved.iter().any(|&value| value),
            "The mapped donor clip produces no motion from the target rest pose"
        );
        for (track, moved) in tracks.iter_mut().zip(moved) {
            if !moved {
                *track = Vec::new();
            }
        }
        let mut clip = AnimationClip {
            duration: source_clip.duration,
            tracks,
        };
        if let Some(contact) = contact {
            contact.apply(self, &mut clip, &times, track_count)?;
        }
        clip.validate(self.joints.len())?;
        validate_transform_ranges(&self.joints, std::slice::from_ref(&clip))?;
        Ok(clip)
    }
}

fn unique_index(mut matches: impl Iterator<Item = usize>, role: &str, name: &str) -> Result<usize> {
    let index = matches
        .next()
        .with_context(|| format!("{role} {name:?} was not found"))?;
    ensure!(matches.next().is_none(), "{role} {name:?} is ambiguous");
    Ok(index)
}

fn resolve_joint(skin: &SkinAsset, role: &str, name: &str) -> Result<usize> {
    ensure!(
        !name.trim().is_empty() && name.len() <= SkinAsset::MAX_JOINT_NAME_BYTES,
        "{role} joint mapping needs a valid name"
    );
    unique_index(
        (0..skin.joints.len()).filter(|&index| skin.joint_name(index) == Some(name)),
        &format!("{role} joint"),
        name,
    )
}

fn relevant_joints(joints: &[SkeletonJoint], selected: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut included: Vec<_> = (0..joints.len()).map(selected).collect();
    for (index, joint) in joints.iter().enumerate().rev() {
        if included[index]
            && let Some(parent) = joint.parent
        {
            included[usize::from(parent)] = true;
        }
    }
    included
        .iter()
        .enumerate()
        .filter_map(|(index, &included)| included.then_some(index))
        .collect()
}

#[derive(Clone, Copy)]
struct ModelPose {
    rotation: DQuat,
    position: DVec3,
    scale: f64,
}

impl ModelPose {
    const IDENTITY: Self = Self {
        rotation: DQuat::IDENTITY,
        position: DVec3::ZERO,
        scale: 1.0,
    };

    fn compose(self, local: JointTransform) -> Self {
        let rotation = Quat::from_array(local.rotation).as_dquat().normalize();
        let position = Vec3::from_array(local.translation).as_dvec3();
        Self {
            rotation: (self.rotation * rotation).normalize(),
            position: self.position + self.rotation * (position * self.scale),
            scale: self.scale * f64::from(local.scale[0]),
        }
    }
}

fn parent_pose(pose: &[ModelPose], joint: SkeletonJoint) -> ModelPose {
    joint
        .parent
        .map_or(ModelPose::IDENTITY, |parent| pose[usize::from(parent)])
}

fn rest_pose(
    skin: &SkinAsset,
    order: &[usize],
    clip: Option<&AnimationClip>,
    role: &str,
) -> Result<Vec<ModelPose>> {
    let mut rest = vec![ModelPose::IDENTITY; skin.joints.len()];
    for &index in order {
        let joint = skin.joints[index];
        let label = || {
            format!(
                "{role} joint {:?} (index {index})",
                skin.joint_name(index).unwrap_or("unnamed")
            )
        };
        let uniform = Vec3::splat(joint.rest.scale[0]);
        let tolerance = joint.rest.scale[0] * SCALE_TOLERANCE;
        ensure!(
            Vec3::from_array(joint.rest.scale).abs_diff_eq(uniform, tolerance),
            "{} has non-uniform rest scale in the mapped hierarchy",
            label()
        );
        if let Some(clip) = clip {
            ensure!(
                clip.tracks[index].iter().all(|key| {
                    Vec3::from_array(key.transform.scale).abs_diff_eq(uniform, tolerance)
                }),
                "{} changes scale relative to rest in the selected donor clip",
                label()
            );
        }
        rest[index] = parent_pose(&rest, joint).compose(joint.rest);
    }
    Ok(rest)
}

fn sample_times(
    clip: &AnimationClip,
    order: &[usize],
    track_count: usize,
) -> Result<BTreeSet<u32>> {
    let limit = MAX_SAMPLES.min(MAX_FILE_BYTES / size_of::<JointKeyframe>() / track_count);
    let intervals = (f64::from(clip.duration) * SAMPLE_RATE).ceil();
    ensure!(
        intervals < limit as f64,
        "Retargeted clip exceeds the bake sample limit"
    );
    // Nonnegative float bit patterns sort chronologically, with signed zero canonicalized.
    let mut times = BTreeSet::from([0, clip.duration.to_bits()]);
    for tick in 1..intervals as u32 {
        times.insert(((f64::from(tick) / SAMPLE_RATE) as f32).to_bits());
    }
    for key in order.iter().flat_map(|&index| &clip.tracks[index]) {
        times.insert(if key.time == 0.0 {
            0
        } else {
            key.time.to_bits()
        });
        ensure!(
            times.len() <= limit,
            "Retargeted clip exceeds the bake sample limit"
        );
    }
    Ok(times)
}

fn differs_from_rest(local: JointTransform, rest: JointTransform) -> bool {
    let rotation = Quat::from_array(local.rotation).normalize();
    let rest_rotation = Quat::from_array(rest.rotation).normalize();
    !Vec3::from_array(local.translation).abs_diff_eq(rest.translation.into(), 0.000001)
        || !(rotation.abs_diff_eq(rest_rotation, 0.000001)
            || rotation.abs_diff_eq(-rest_rotation, 0.000001))
}

#[cfg(test)]
mod tests;
