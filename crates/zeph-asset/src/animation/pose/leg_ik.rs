use anyhow::{Result, ensure};
use glam::{DMat3, DMat4, DQuat, DVec3, Vec3};

use super::{CorrectedJoint, SkinPose};
use crate::animation::{MAX_JOINTS, SkinAsset};

#[cfg(test)]
mod tests;

impl SkinAsset {
    /// Returns the model-space position composed from the joint's rest hierarchy.
    pub fn rest_joint_position(&self, joint: usize) -> Option<Vec3> {
        let mut joint = self.joints.get(joint)?;
        let mut world = joint.rest.matrix().as_dmat4();
        while let Some(parent) = joint.parent {
            joint = &self.joints[usize::from(parent)];
            world = joint.rest.matrix().as_dmat4() * world;
        }
        Some(world.w_axis.truncate().as_vec3())
    }

    /// Translates a joint and its descendants in model space.
    pub fn translate_pose_joint(
        &self,
        pose: &mut SkinPose,
        joint: usize,
        offset: Vec3,
    ) -> Result<()> {
        self.check_correction_pose(pose)?;
        ensure!(
            joint < self.joints.len(),
            "pose joint index is out of range"
        );
        ensure!(offset.is_finite(), "pose joint offset must be finite");
        if offset != Vec3::ZERO {
            self.correct_subtrees(pose, [(joint, DMat4::from_translation(offset.as_dvec3()))])?;
        }
        Ok(())
    }

    /// Solves a direct hip, knee and ankle chain with model-space targets and bend direction.
    pub fn apply_leg_ik(
        &self,
        pose: &mut SkinPose,
        chain: [usize; 3],
        target: Vec3,
        knee_hint: Vec3,
        ground_up: Vec3,
        weight: f32,
    ) -> Result<()> {
        self.check_correction_pose(pose)?;
        let [hip_index, knee_index, ankle_index] = chain;
        ensure!(
            chain.iter().all(|&joint| joint < self.joints.len())
                && self.joints[knee_index].parent.map(usize::from) == Some(hip_index)
                && self.joints[ankle_index].parent.map(usize::from) == Some(knee_index),
            "leg IK requires a direct hip, knee and ankle chain"
        );
        ensure!(
            target.is_finite() && knee_hint.is_finite() && ground_up.is_finite(),
            "leg IK target and directions must be finite"
        );
        ensure!(
            (0.0..=1.0).contains(&weight),
            "leg IK weight must be in 0..=1"
        );
        if weight == 0.0 {
            return Ok(());
        }

        let [hip, knee, ankle] = chain.map(|index| pose.globals[index].w_axis.truncate());
        let upper = knee - hip;
        let lower = ankle - knee;
        let (Some(upper_direction), Some(lower_direction)) =
            (upper.try_normalize(), lower.try_normalize())
        else {
            return Ok(());
        };

        let goal = target.as_dvec3() - hip;
        let axis = goal
            .try_normalize()
            .or_else(|| (ankle - hip).try_normalize())
            .unwrap_or(upper_direction);
        let bend = bend_direction(axis, knee_hint.as_dvec3(), upper_direction);
        let (solved_upper, solved_lower) =
            solve_directions(axis, bend, goal.length(), upper.length(), lower.length());

        let hip_rotation = DQuat::from_rotation_arc(upper_direction, solved_upper);
        let knee_rotation =
            DQuat::from_rotation_arc(lower_direction, hip_rotation.conjugate() * solved_lower);
        let foot_rotation = DQuat::from_rotation_arc(
            DVec3::Y,
            ground_up.as_dvec3().try_normalize().unwrap_or(DVec3::Y),
        );
        let blend = |rotation| DQuat::IDENTITY.slerp(rotation, f64::from(weight));
        let hip_rotation = blend(hip_rotation);
        let knee_rotation = hip_rotation * blend(knee_rotation);
        let new_knee = hip + hip_rotation * upper;
        let new_ankle = new_knee + knee_rotation * lower;
        // Keep the animated foot orientation in model space before applying the slope.
        self.correct_subtrees(
            pose,
            [
                (hip_index, pivot_transform(hip_rotation, hip, hip)),
                (knee_index, pivot_transform(knee_rotation, knee, new_knee)),
                (
                    ankle_index,
                    pivot_transform(blend(foot_rotation), ankle, new_ankle),
                ),
            ],
        )
    }

    fn check_correction_pose(&self, pose: &SkinPose) -> Result<()> {
        ensure!(
            pose.skeleton == Some(self.skeleton_hash),
            "pose does not match the skin skeleton"
        );
        Ok(())
    }

    fn correct_subtrees<const N: usize>(
        &self,
        pose: &mut SkinPose,
        corrections: [(usize, DMat4); N],
    ) -> Result<()> {
        pose.corrections.clear();
        let mut inherited = [None; MAX_JOINTS];
        for (index, joint) in self.joints.iter().enumerate() {
            let correction = corrections
                .iter()
                .position(|&(root, _)| root == index)
                .or_else(|| {
                    joint
                        .parent
                        .and_then(|parent| inherited[usize::from(parent)])
                });
            inherited[index] = correction;
            let Some(correction) = correction else {
                continue;
            };
            let correction = corrections[correction].1;
            let world = correction * pose.globals[index];
            let skin = (world * self.inverse_bind[index]).as_mat4();
            let normals = (DMat3::from_mat4(correction) * pose.normals[index].as_dmat3()).as_mat3();
            ensure!(
                world.w_axis.as_vec4().is_finite() && skin.is_finite() && normals.is_finite(),
                "non-finite corrected skin matrix at joint {index}"
            );
            pose.corrections.push(CorrectedJoint {
                index,
                world,
                skin,
                normals,
            });
        }
        for joint in pose.corrections.drain(..) {
            pose.globals[joint.index] = joint.world;
            pose.palette[joint.index] = joint.skin;
            pose.normals[joint.index] = joint.normals;
        }
        Ok(())
    }
}

fn bend_direction(axis: DVec3, hint: DVec3, upper: DVec3) -> DVec3 {
    let projected = |direction: DVec3| {
        let bend = direction - axis * direction.dot(axis);
        (bend.length_squared() > 1e-12).then(|| bend.normalize())
    };
    hint.try_normalize()
        .and_then(projected)
        .or_else(|| projected(upper))
        .unwrap_or_else(|| axis.any_orthonormal_vector())
}

fn solve_directions(
    axis: DVec3,
    bend: DVec3,
    distance: f64,
    upper: f64,
    lower: f64,
) -> (DVec3, DVec3) {
    let minimum = (upper - lower).abs();
    let maximum = upper + lower;
    if distance >= maximum {
        return (axis, axis);
    }
    if distance <= minimum {
        let upper_direction = match upper.total_cmp(&lower) {
            std::cmp::Ordering::Greater => axis,
            std::cmp::Ordering::Less => -axis,
            std::cmp::Ordering::Equal => bend,
        };
        return (upper_direction, -upper_direction);
    }
    let difference = (upper - lower) * maximum / distance;
    // Twice the triangle height from Heron's formula.
    let side =
        ((maximum - distance) * (maximum + distance) * (distance - minimum) * (distance + minimum))
            .sqrt()
            / distance;
    (
        (axis * (distance + difference) + bend * side).normalize(),
        (axis * (distance - difference) - bend * side).normalize(),
    )
}

fn pivot_transform(rotation: DQuat, from: DVec3, to: DVec3) -> DMat4 {
    DMat4::from_rotation_translation(rotation, to - rotation * from)
}
