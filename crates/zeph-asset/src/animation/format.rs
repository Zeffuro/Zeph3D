use anyhow::{Context, Result, ensure};

use super::{
    AnimationClip, JointKeyframe, JointTransform, MAX_CLIPS, MAX_JOINTS, SkeletonJoint, SkinAsset,
    SkinVertex,
};
use crate::{
    Asset, AssetKind, ContentHash, MAX_FILE_BYTES, MeshMaterial, MeshVertex, Reader, content_hash,
};

const HEADER_BYTES: usize = 24;
const JOINT_BYTES: usize = 42;
const KEY_BYTES: usize = 44;
const VERTEX_BYTES: usize = 72;
const NO_PARENT: u16 = u16::MAX;

impl SkinAsset {
    pub fn encode_payload(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(
            encoded_size(&self.joints, &self.clips, &self.vertices, &self.indices)
                .expect("validated skin size"),
        );
        for count in [
            self.joints.len(),
            self.clips.len(),
            self.vertices.len(),
            self.indices.len(),
        ] {
            write_count(&mut bytes, count);
        }
        write_floats(
            &mut bytes,
            [self.material.metallic, self.material.roughness],
        );
        for joint in &self.joints {
            write_joint(&mut bytes, joint);
        }
        for clip in &self.clips {
            write_floats(&mut bytes, [clip.duration]);
            for track in &clip.tracks {
                write_count(&mut bytes, track.len());
                for key in track {
                    write_floats(&mut bytes, [key.time]);
                    write_transform(&mut bytes, key.transform);
                }
            }
        }
        for vertex in &self.vertices {
            write_floats(&mut bytes, vertex.vertex.position);
            write_floats(&mut bytes, vertex.vertex.normal);
            write_floats(&mut bytes, vertex.vertex.uv);
            write_floats(&mut bytes, vertex.vertex.color);
            for joint in vertex.joints {
                bytes.extend(joint.to_le_bytes());
            }
            write_floats(&mut bytes, vertex.weights);
        }
        for index in &self.indices {
            bytes.extend(index.to_le_bytes());
        }
        bytes
    }

    pub fn decode(asset: &Asset<'_>) -> Result<Self> {
        ensure!(
            asset.kind == AssetKind::Animation,
            "asset {} is not animation",
            asset.id
        );
        ensure!(
            asset.schema_version == Self::SCHEMA_VERSION,
            "unsupported animation schema version {}",
            asset.schema_version
        );
        ensure!(
            asset.payload.len() <= MAX_FILE_BYTES,
            "animation payload exceeds the size limit"
        );
        let mut input = Reader(asset.payload);
        let joint_count = input.u32()? as usize;
        let clip_count = input.u32()? as usize;
        let vertex_count = input.u32()? as usize;
        let index_count = input.u32()? as usize;
        ensure!(
            (1..=MAX_JOINTS).contains(&joint_count),
            "invalid skeleton joint count"
        );
        ensure!(
            (1..=MAX_CLIPS).contains(&clip_count),
            "invalid animation clip count"
        );
        let [metallic, roughness] = input.floats()?;
        let material = MeshMaterial {
            metallic,
            roughness,
        };
        material.validate()?;
        let joints = (0..joint_count)
            .map(|_| read_joint(&mut input))
            .collect::<Result<_>>()?;
        let mesh_bytes =
            mesh_size(vertex_count, index_count).context("skin mesh exceeds the size limit")?;
        let clip_bytes = input
            .0
            .len()
            .checked_sub(mesh_bytes)
            .context("truncated skin mesh")?;
        let mut clip_data = Reader(input.take(clip_bytes)?);
        let clips = (0..clip_count)
            .map(|_| read_clip(&mut clip_data, joint_count))
            .collect::<Result<_>>()?;
        ensure!(
            clip_data.0.is_empty(),
            "unexpected data after animation clips"
        );
        let vertices = (0..vertex_count)
            .map(|_| read_vertex(&mut input))
            .collect::<Result<_>>()?;
        let indices = (0..index_count)
            .map(|_| input.u32())
            .collect::<Result<_>>()?;
        Self::new(joints, clips, vertices, indices, material)
    }
}

pub(super) fn encoded_size(
    joints: &[SkeletonJoint],
    clips: &[AnimationClip],
    vertices: &[SkinVertex],
    indices: &[u32],
) -> Result<usize> {
    let size = || {
        let mut size = (HEADER_BYTES + joints.len() * JOINT_BYTES)
            .checked_add(mesh_size(vertices.len(), indices.len())?)?;
        for clip in clips {
            size = size.checked_add(4 + clip.tracks.len().checked_mul(4)?)?;
            for track in &clip.tracks {
                size = size.checked_add(track.len().checked_mul(KEY_BYTES)?)?;
            }
        }
        Some(size)
    };
    size()
        .filter(|&size| size <= MAX_FILE_BYTES)
        .context("animation payload exceeds the size limit")
}

fn mesh_size(vertices: usize, indices: usize) -> Option<usize> {
    vertices
        .checked_mul(VERTEX_BYTES)?
        .checked_add(indices.checked_mul(4)?)
}

pub(super) fn skeleton_hash(joints: &[SkeletonJoint]) -> ContentHash {
    let mut bytes = Vec::with_capacity(joints.len() * JOINT_BYTES);
    for joint in joints {
        write_joint(&mut bytes, joint);
    }
    content_hash(&bytes)
}

fn write_count(bytes: &mut Vec<u8>, count: usize) {
    bytes.extend((count as u32).to_le_bytes());
}

fn write_floats<const N: usize>(bytes: &mut Vec<u8>, floats: [f32; N]) {
    for value in floats {
        bytes.extend(value.to_le_bytes());
    }
}

fn write_joint(bytes: &mut Vec<u8>, joint: &SkeletonJoint) {
    bytes.extend(joint.parent.unwrap_or(NO_PARENT).to_le_bytes());
    write_transform(bytes, joint.rest);
}

fn write_transform(bytes: &mut Vec<u8>, transform: JointTransform) {
    write_floats(bytes, transform.translation);
    write_floats(bytes, transform.rotation);
    write_floats(bytes, transform.scale);
}

fn read_joint(input: &mut Reader<'_>) -> Result<SkeletonJoint> {
    let parent = input.u16()?;
    Ok(SkeletonJoint {
        parent: (parent != NO_PARENT).then_some(parent),
        rest: read_transform(input)?,
    })
}

fn read_transform(input: &mut Reader<'_>) -> Result<JointTransform> {
    Ok(JointTransform {
        translation: input.floats()?,
        rotation: input.floats()?,
        scale: input.floats()?,
    })
}

fn read_clip(input: &mut Reader<'_>, joint_count: usize) -> Result<AnimationClip> {
    let [duration] = input.floats()?;
    let tracks = (0..joint_count)
        .map(|_| read_track(input))
        .collect::<Result<_>>()?;
    Ok(AnimationClip { duration, tracks })
}

fn read_track(input: &mut Reader<'_>) -> Result<Vec<JointKeyframe>> {
    let count = input.u32()? as usize;
    let bytes = count
        .checked_mul(KEY_BYTES)
        .context("animation track size overflow")?;
    let mut input = Reader(input.take(bytes)?);
    (0..count)
        .map(|_| {
            let [time] = input.floats()?;
            Ok(JointKeyframe {
                time,
                transform: read_transform(&mut input)?,
            })
        })
        .collect()
}

fn read_vertex(input: &mut Reader<'_>) -> Result<SkinVertex> {
    Ok(SkinVertex {
        vertex: MeshVertex {
            position: input.floats()?,
            normal: input.floats()?,
            uv: input.floats()?,
            color: input.floats()?,
        },
        joints: [input.u16()?, input.u16()?, input.u16()?, input.u16()?],
        weights: input.floats()?,
    })
}
