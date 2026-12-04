mod append;
mod format;
mod pose;
mod retarget;
mod surfaces;

#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use glam::{DMat3, DMat4, Mat4, Quat, Vec3};
use serde::Deserialize;

use crate::{ContentHash, MeshMaterial, MeshVertex};

pub use pose::{SkinPose, SkinTangentFrame};
pub use retarget::{
    RetargetClipRecipe, RetargetFootContact, RetargetGroundContact, RetargetJointMapping,
    RetargetProfile, RetargetTranslation,
};
pub use surfaces::{SkinPrimitive, SkinSurfaces};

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
    joint_names: Vec<Option<String>>,
    clip_names: Option<Vec<String>>,
    clips: Vec<AnimationClip>,
    vertices: Vec<SkinVertex>,
    indices: Vec<u32>,
    material: MeshMaterial,
    surfaces: Option<SkinSurfaces>,
}

struct ImportedBindings {
    inverse_bind: Vec<[[f32; 4]; 4]>,
    clip_names: Vec<String>,
}

impl SkinAsset {
    pub const SCHEMA_VERSION: u16 = 1;
    pub const IMPORTED_SCHEMA_VERSION: u16 = 2;
    pub const SURFACES_SCHEMA_VERSION: u16 = 3;
    pub const JOINT_NAMES_SCHEMA_VERSION: u16 = 4;
    pub const MAX_JOINT_NAME_BYTES: usize = u8::MAX as usize;

    pub fn new(
        joints: Vec<SkeletonJoint>,
        clips: Vec<AnimationClip>,
        vertices: Vec<SkinVertex>,
        indices: Vec<u32>,
        material: MeshMaterial,
    ) -> Result<Self> {
        Self::with_bindings(joints, clips, vertices, indices, material, None)
    }

    pub fn new_imported(
        joints: Vec<SkeletonJoint>,
        clips: Vec<AnimationClip>,
        vertices: Vec<SkinVertex>,
        indices: Vec<u32>,
        material: MeshMaterial,
        inverse_bind: Vec<[[f32; 4]; 4]>,
        clip_names: Vec<String>,
    ) -> Result<Self> {
        Self::with_bindings(
            joints,
            clips,
            vertices,
            indices,
            material,
            Some(ImportedBindings {
                inverse_bind,
                clip_names,
            }),
        )
    }

    fn with_bindings(
        joints: Vec<SkeletonJoint>,
        clips: Vec<AnimationClip>,
        vertices: Vec<SkinVertex>,
        indices: Vec<u32>,
        material: MeshMaterial,
        imported: Option<ImportedBindings>,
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
        let names = imported.as_ref().map(|data| data.clip_names.as_slice());
        if let Some(names) = names {
            ensure!(
                names.len() == clips.len() && names.iter().all(|name| valid_clip_name(name)),
                "imported clips require nonblank display names of at most 255 bytes"
            );
        }
        format::encoded_size(&joints, &clips, &vertices, &indices, names)?;
        material.validate()?;
        for (index, clip) in clips.iter().enumerate() {
            clip.validate(joints.len())
                .with_context(|| format!("animation clip {index}"))?;
        }
        validate_transform_ranges(&joints, &clips)?;
        let (inverse_bind, clip_names) = if let Some(imported) = imported {
            ensure!(
                imported.inverse_bind.len() == joints.len(),
                "imported skin must specify one inverse bind matrix per joint"
            );
            let bindings = imported
                .inverse_bind
                .into_iter()
                .enumerate()
                .map(|(index, matrix)| {
                    validate_inverse_bind(matrix)
                        .with_context(|| format!("joint {index} inverse bind"))
                })
                .collect::<Result<Vec<_>>>()?;
            (bindings, Some(imported.clip_names))
        } else {
            (inverse_bind(&joints)?, None)
        };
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
        let skeleton_hash = format::skeleton_hash(
            &joints,
            clip_names.as_ref().map(|_| inverse_bind.as_slice()),
        );
        Ok(Self {
            joints,
            inverse_bind,
            skeleton_hash,
            joint_names: Vec::new(),
            clip_names,
            clips,
            vertices,
            indices,
            material,
            surfaces: None,
        })
    }

    pub fn schema_version(&self) -> u16 {
        if !self.joint_names.is_empty() {
            Self::JOINT_NAMES_SCHEMA_VERSION
        } else if self.surfaces.is_some() {
            Self::SURFACES_SCHEMA_VERSION
        } else if self.clip_names.is_some() {
            Self::IMPORTED_SCHEMA_VERSION
        } else {
            Self::SCHEMA_VERSION
        }
    }

    pub fn clip_name(&self, index: usize) -> Option<&str> {
        self.clip_names.as_ref()?.get(index).map(String::as_str)
    }

    pub fn joint_name(&self, index: usize) -> Option<&str> {
        self.joint_names.get(index)?.as_deref()
    }

    pub fn with_joint_names(mut self, names: Vec<Option<String>>) -> Result<Self> {
        ensure!(
            self.clip_names.is_some(),
            "joint names require imported bindings"
        );
        ensure!(
            names.len() == self.joints.len(),
            "joint names must align with the skeleton joints"
        );
        ensure!(
            names
                .iter()
                .flatten()
                .all(|name| { (1..=Self::MAX_JOINT_NAME_BYTES).contains(&name.len()) }),
            "joint names must contain 1 to {} bytes",
            Self::MAX_JOINT_NAME_BYTES
        );
        self.joint_names = if names.iter().any(Option::is_some) {
            names
        } else {
            Vec::new()
        };
        let core_bytes = self.encoded_core_size()?;
        if let Some(surfaces) = &self.surfaces {
            surfaces.validate(self.vertices.len(), &self.indices, core_bytes)?;
        }
        Ok(self)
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

    pub fn with_surfaces(mut self, surfaces: SkinSurfaces) -> Result<Self> {
        ensure!(
            self.clip_names.is_some(),
            "skin surfaces require imported bindings"
        );
        surfaces.validate(
            self.vertices.len(),
            &self.indices,
            self.encoded_core_size()?,
        )?;
        self.surfaces = Some(surfaces);
        Ok(self)
    }

    pub fn surfaces(&self) -> Option<&SkinSurfaces> {
        self.surfaces.as_ref()
    }
}

fn valid_clip_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= u8::MAX as usize && !name.chars().any(char::is_control)
}

fn validate_inverse_bind(columns: [[f32; 4]; 4]) -> Result<DMat4> {
    let bind = Mat4::from_cols_array_2d(&columns).as_dmat4();
    ensure!(
        bind.is_finite()
            && [columns[0][3], columns[1][3], columns[2][3], columns[3][3]] == [0.0, 0.0, 0.0, 1.0],
        "inverse bind must be a finite affine matrix"
    );
    let linear = DMat3::from_mat4(bind);
    ensure!(
        linear.determinant() > 0.0,
        "inverse bind must be invertible and orientation preserving"
    );
    let frobenius_norm = |matrix: DMat3| {
        (matrix.x_axis.length_squared()
            + matrix.y_axis.length_squared()
            + matrix.z_axis.length_squared())
        .sqrt()
    };
    let high = frobenius_norm(linear);
    let inverse_high = frobenius_norm(linear.inverse());
    ensure!(
        high <= 3.0_f64.sqrt() * MAX_SCALE
            && inverse_high <= 3.0_f64.sqrt() / MIN_SCALE
            && high * inverse_high <= 3.0 * MAX_CONDITION
            && bind.w_axis.truncate().length() <= MAX_TRANSLATION,
        "inverse bind exceeds supported transform bounds"
    );
    Ok(bind)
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
