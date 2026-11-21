mod format;
mod pose;

#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use glam::{DMat4, Mat4, Quat, Vec3};
use serde::Deserialize;

use crate::{ContentHash, MeshMaterial, MeshVertex};

pub use pose::SkinPose;

const MAX_JOINTS: usize = 1024;
const MAX_CLIPS: usize = 256;
const UNIT_TOLERANCE: f32 = 0.0001;
const MIN_SCALE: f64 = 0.0001;
const MAX_SCALE: f64 = 10_000.0;
const MAX_CONDITION: f64 = 256.0;
const MAX_TRANSLATION: f64 = 100_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointTransform {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Default for JointTransform {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    }
}

impl JointTransform {
    fn validate(self) -> Result<()> {
        ensure!(
            self.translation.iter().all(|value| value.is_finite()),
            "non-finite joint translation"
        );
        ensure!(
            (Quat::from_array(self.rotation).length_squared() - 1.0).abs() <= UNIT_TOLERANCE,
            "joint rotation must be a unit quaternion"
        );
        ensure!(
            self.scale
                .iter()
                .all(|value| value.is_finite() && *value > 0.0),
            "joint scale must be finite and positive"
        );
        Ok(())
    }

    fn matrix(self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            self.scale.into(),
            Quat::from_array(self.rotation).normalize(),
            self.translation.into(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkeletonJoint {
    pub parent: Option<u16>,
    pub rest: JointTransform,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointKeyframe {
    pub time: f32,
    pub transform: JointTransform,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationClip {
    pub duration: f32,
    pub tracks: Vec<Vec<JointKeyframe>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkinVertex {
    pub vertex: MeshVertex,
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

#[derive(Debug, PartialEq)]
pub struct SkinAsset {
    joints: Vec<SkeletonJoint>,
    inverse_bind: Vec<DMat4>,
    skeleton_hash: ContentHash,
    clips: Vec<AnimationClip>,
    vertices: Vec<SkinVertex>,
    indices: Vec<u32>,
    material: MeshMaterial,
}

impl SkinAsset {
    pub const SCHEMA_VERSION: u16 = 1;

    pub fn new(
        joints: Vec<SkeletonJoint>,
        clips: Vec<AnimationClip>,
        vertices: Vec<SkinVertex>,
        indices: Vec<u32>,
        material: MeshMaterial,
    ) -> Result<Self> {
        ensure!(
            (1..=MAX_JOINTS).contains(&joints.len()),
            "invalid skeleton joint count"
        );
        ensure!(
            (1..=MAX_CLIPS).contains(&clips.len()),
            "invalid animation clip count"
        );
        ensure!(
            !vertices.is_empty() && !indices.is_empty() && indices.len().is_multiple_of(3),
            "skin mesh must contain indexed triangles"
        );
        format::encoded_size(&joints, &clips, &vertices, &indices)?;
        material.validate()?;
        for (index, clip) in clips.iter().enumerate() {
            clip.validate(joints.len())
                .with_context(|| format!("animation clip {index}"))?;
        }
        validate_transform_ranges(&joints, &clips)?;
        let inverse_bind = inverse_bind(&joints)?;
        ensure!(
            indices
                .iter()
                .all(|&index| (index as usize) < vertices.len()),
            "skin mesh index is outside the vertex buffer"
        );
        for (index, vertex) in vertices.iter().enumerate() {
            vertex
                .validate(joints.len())
                .with_context(|| format!("skin vertex {index}"))?;
        }
        let skeleton_hash = format::skeleton_hash(&joints);
        Ok(Self {
            joints,
            inverse_bind,
            skeleton_hash,
            clips,
            vertices,
            indices,
            material,
        })
    }

    pub fn joints(&self) -> &[SkeletonJoint] {
        &self.joints
    }

    pub fn clips(&self) -> &[AnimationClip] {
        &self.clips
    }

    pub fn vertices(&self) -> &[SkinVertex] {
        &self.vertices
    }

    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    pub fn material(&self) -> MeshMaterial {
        self.material
    }
}

fn inverse_bind(joints: &[SkeletonJoint]) -> Result<Vec<DMat4>> {
    let mut globals = Vec::with_capacity(joints.len());
    let mut inverse_bind = Vec::with_capacity(joints.len());
    for (index, joint) in joints.iter().enumerate() {
        let mut world = joint.rest.matrix().as_dmat4();
        if let Some(parent) = joint.parent {
            world = *globals
                .get(usize::from(parent))
                .with_context(|| format!("parent must precede joint {index}"))?
                * world;
        }
        let determinant = world.determinant();
        ensure!(
            world.is_finite() && determinant.is_finite() && determinant > 0.0,
            "non-invertible rest transform at joint {index}"
        );
        let bind = world.inverse();
        ensure!(bind.is_finite(), "non-finite inverse bind at joint {index}");
        globals.push(world);
        inverse_bind.push(bind);
    }
    Ok(inverse_bind)
}

#[derive(Clone, Copy)]
struct TransformRange {
    low: f64,
    high: f64,
    condition: f64,
    translation: f64,
}

impl TransformRange {
    fn new(transform: JointTransform) -> Self {
        let scale = Vec3::from_array(transform.scale);
        let low = f64::from(scale.min_element());
        let high = f64::from(scale.max_element());
        Self {
            low,
            high,
            condition: high / low,
            translation: Vec3::from_array(transform.translation).as_dvec3().length(),
        }
    }

    fn include(&mut self, transform: JointTransform) {
        let other = Self::new(transform);
        self.low = self.low.min(other.low);
        self.high = self.high.max(other.high);
        self.condition = self.condition.max(other.condition);
        self.translation = self.translation.max(other.translation);
    }

    fn under(self, parent: Self) -> Self {
        Self {
            low: self.low * parent.low,
            high: self.high * parent.high,
            condition: self.condition * parent.condition,
            translation: self.translation * parent.high + parent.translation,
        }
    }
}

fn validate_transform_ranges(joints: &[SkeletonJoint], clips: &[AnimationClip]) -> Result<()> {
    let mut hierarchy = Vec::with_capacity(joints.len());
    for (index, joint) in joints.iter().enumerate() {
        joint
            .rest
            .validate()
            .with_context(|| format!("joint {index} rest transform"))?;
        let mut range = TransformRange::new(joint.rest);
        for key in clips.iter().flat_map(|clip| &clip.tracks[index]) {
            range.include(key.transform);
        }
        if let Some(parent) = joint.parent {
            let parent = hierarchy
                .get(usize::from(parent))
                .with_context(|| format!("parent must precede joint {index}"))?;
            range = range.under(*parent);
        }
        // Per-axis scale ratios stay bounded through interpolation and crossfades.
        ensure!(
            range.low >= MIN_SCALE && range.high <= MAX_SCALE && range.condition <= MAX_CONDITION,
            "joint {index} hierarchy scale exceeds the supported range"
        );
        ensure!(
            range.translation <= MAX_TRANSLATION,
            "joint {index} hierarchy translation exceeds the supported range"
        );
        hierarchy.push(range);
    }
    Ok(())
}

impl AnimationClip {
    fn validate(&self, joint_count: usize) -> Result<()> {
        ensure!(
            self.duration.is_finite() && self.duration > 0.0,
            "invalid clip duration"
        );
        ensure!(
            self.tracks.len() == joint_count,
            "clip must have one track per joint"
        );
        for track in &self.tracks {
            let mut last_time = f32::NEG_INFINITY;
            for key in track {
                ensure!(
                    (0.0..=self.duration).contains(&key.time) && key.time > last_time,
                    "key times must increase within the clip duration"
                );
                key.transform.validate()?;
                last_time = key.time;
            }
        }
        Ok(())
    }
}

impl SkinVertex {
    fn validate(&self, joint_count: usize) -> Result<()> {
        self.vertex.validate()?;
        ensure!(
            self.vertex
                .position
                .iter()
                .all(|value| f64::from(value.abs()) <= MAX_TRANSLATION),
            "skin vertex position outside the supported range"
        );
        let normal_length_squared = glam::Vec3::from_array(self.vertex.normal).length_squared();
        ensure!(
            normal_length_squared.is_finite() && normal_length_squared > 0.0,
            "skin vertex must have a nonzero normal"
        );
        ensure!(
            self.joints
                .iter()
                .all(|&joint| usize::from(joint) < joint_count),
            "skin vertex joint is out of range"
        );
        ensure!(
            self.weights
                .iter()
                .all(|weight| (0.0..=1.0).contains(weight))
                && (self.weights.iter().sum::<f32>() - 1.0).abs() <= UNIT_TOLERANCE,
            "skin vertex weights must be in 0..=1 and sum to one"
        );
        Ok(())
    }
}
