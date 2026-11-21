use anyhow::{Context, Result, ensure};
use glam::{DMat3, DMat4, Mat3, Mat4, Quat, Vec3};

use super::{AnimationClip, JointKeyframe, JointTransform, SkinAsset, SkinVertex};
use crate::{ContentHash, MeshVertex};

#[derive(Default)]
pub struct SkinPose {
    skeleton: Option<ContentHash>,
    globals: Vec<DMat4>,
    palette: Vec<Mat4>,
    normals: Vec<Mat3>,
}

impl SkinPose {
    pub fn palette(&self) -> &[Mat4] {
        if self.skeleton.is_some() {
            &self.palette
        } else {
            &[]
        }
    }
}

impl SkinAsset {
    pub fn sample_pose(
        &self,
        clip: usize,
        time: f32,
        looping: bool,
        pose: &mut SkinPose,
    ) -> Result<()> {
        pose.skeleton = None;
        let (clip, time) = self.playback(clip, time, looping)?;
        self.build_pose(pose, |index, rest| {
            sample_track(&clip.tracks[index], time, rest)
        })
    }

    pub fn sample_blended_pose(
        &self,
        first: (usize, f32),
        second: (usize, f32),
        blend: f32,
        looping: bool,
        pose: &mut SkinPose,
    ) -> Result<()> {
        pose.skeleton = None;
        ensure!(
            (0.0..=1.0).contains(&blend),
            "animation blend must be in 0..=1"
        );
        let (first_clip, first_time) = self.playback(first.0, first.1, looping)?;
        let (second_clip, second_time) = self.playback(second.0, second.1, looping)?;
        self.build_pose(pose, |index, rest| {
            let first = sample_track(&first_clip.tracks[index], first_time, rest);
            let second = sample_track(&second_clip.tracks[index], second_time, rest);
            blend_transforms(first, second, blend)
        })
    }

    pub fn skin_vertices(&self, pose: &SkinPose, vertices: &mut Vec<MeshVertex>) -> Result<()> {
        ensure!(
            pose.skeleton == Some(self.skeleton_hash),
            "pose does not match the skin skeleton"
        );
        vertices.clear();
        vertices.reserve(self.vertices.len());
        let result = self.vertices.iter().try_for_each(|vertex| {
            vertices.push(deform_vertex(vertex, pose)?);
            Ok(())
        });
        if result.is_err() {
            vertices.clear();
        }
        result
    }

    fn playback(&self, clip: usize, time: f32, looping: bool) -> Result<(&AnimationClip, f32)> {
        let clip = self
            .clips
            .get(clip)
            .context("animation clip index is out of range")?;
        ensure!(time.is_finite(), "animation time must be finite");
        let time = if looping {
            let wrapped = time.rem_euclid(clip.duration);
            if wrapped < clip.duration {
                wrapped
            } else {
                0.0
            }
        } else {
            time.clamp(0.0, clip.duration)
        };
        Ok((clip, time))
    }

    fn build_pose(
        &self,
        pose: &mut SkinPose,
        mut local: impl FnMut(usize, JointTransform) -> JointTransform,
    ) -> Result<()> {
        pose.globals.clear();
        pose.palette.clear();
        pose.normals.clear();
        pose.globals.reserve(self.joints.len());
        pose.palette.reserve(self.joints.len());
        pose.normals.reserve(self.joints.len());
        for (index, joint) in self.joints.iter().enumerate() {
            let mut world = local(index, joint.rest).matrix().as_dmat4();
            if let Some(parent) = joint.parent {
                world = pose.globals[usize::from(parent)] * world;
            }
            let skin = world * self.inverse_bind[index];
            let linear = DMat3::from_mat4(skin);
            let determinant = linear.determinant();
            ensure!(
                skin.is_finite() && determinant.is_finite() && determinant > 0.0,
                "non-invertible sampled skin matrix at joint {index}"
            );
            let normals = linear.inverse().transpose();
            ensure!(
                normals.is_finite(),
                "non-finite normal matrix at joint {index}"
            );
            pose.globals.push(world);
            pose.palette.push(skin.as_mat4());
            pose.normals.push(normals.as_mat3());
        }
        pose.skeleton = Some(self.skeleton_hash);
        Ok(())
    }
}

fn sample_track(track: &[JointKeyframe], time: f32, rest: JointTransform) -> JointTransform {
    let Some(last) = track.last() else {
        return rest;
    };
    let after = track.partition_point(|key| key.time <= time);
    if after == 0 {
        return track[0].transform;
    }
    let Some(next) = track.get(after) else {
        return last.transform;
    };
    let previous = &track[after - 1];
    blend_transforms(
        previous.transform,
        next.transform,
        (time - previous.time) / (next.time - previous.time),
    )
}

fn blend_transforms(first: JointTransform, second: JointTransform, blend: f32) -> JointTransform {
    let mix = |a, b| Vec3::from_array(a) * (1.0 - blend) + Vec3::from_array(b) * blend;
    JointTransform {
        translation: mix(first.translation, second.translation).to_array(),
        rotation: Quat::from_array(first.rotation)
            .normalize()
            .slerp(Quat::from_array(second.rotation).normalize(), blend)
            .normalize()
            .to_array(),
        scale: mix(first.scale, second.scale).to_array(),
    }
}

fn deform_vertex(source: &SkinVertex, pose: &SkinPose) -> Result<MeshVertex> {
    let mut vertex = source.vertex;
    let mut position = Vec3::ZERO;
    let mut deformation = Mat3::ZERO;
    let mut strongest_joint = 0;
    let mut strongest_weight = 0.0;
    let mut influences = 0;
    let input_normal = Vec3::from_array(vertex.normal).normalize();
    let weight_scale = source.weights.iter().sum::<f32>().recip();
    for (joint, weight) in source.joints.into_iter().zip(source.weights) {
        if weight == 0.0 {
            continue;
        }
        let joint = usize::from(joint);
        let weight = weight * weight_scale;
        position += pose.palette[joint].transform_point3(vertex.position.into()) * weight;
        deformation += Mat3::from_mat4(pose.palette[joint]) * weight;
        influences += 1;
        if weight > strongest_weight {
            strongest_joint = joint;
            strongest_weight = weight;
        }
    }
    let fallback_normal = || pose.normals[strongest_joint] * input_normal;
    let normal = if influences == 1 {
        fallback_normal()
    } else {
        let max = deformation
            .x_axis
            .abs()
            .max(deformation.y_axis.abs())
            .max(deformation.z_axis.abs())
            .max_element();
        let matrix = deformation.as_dmat3() / f64::from(max.max(f32::MIN_POSITIVE));
        if matrix.determinant().abs() > 1e-8 {
            (matrix.inverse().transpose() * input_normal.as_dvec3()).as_vec3()
        } else {
            fallback_normal()
        }
    };
    ensure!(
        position.is_finite() && normal.is_finite(),
        "skinned vertex is non-finite"
    );
    vertex.position = position.to_array();
    vertex.normal = normal.try_normalize().unwrap_or(input_normal).to_array();
    Ok(vertex)
}
