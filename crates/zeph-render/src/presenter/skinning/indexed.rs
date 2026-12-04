use std::{collections::HashMap, ops::Range};

use anyhow::Result;
use zeph_asset::{
    MeshMaterial, MeshSidedness, MeshUvSets, MeshVertex, SkinAsset, SkinTangentFrame,
};
use zeph_rhi::MaterialUvVertex;

use crate::{material_detail, materials::IndexedSurface, skinned::SkinSample};

use super::{Primitive, SkinDrawInput, SkinnedDraw, append_rest_tangents, pose_tangent};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(in crate::presenter) enum IndexedSkinKey {
    Playback {
        clip: u16,
        blend_to: Option<u16>,
        blend_weight: u32,
        looping: bool,
        time: u64,
    },
    Locomotion {
        idle: usize,
        walk: usize,
        idle_time: u32,
        walk_time: u32,
        walk_weight: u32,
        jump: Option<(usize, u32, u32)>,
        fall: Option<(usize, u32, u32)>,
        foot_tick: Option<u64>,
    },
    Machine {
        current: (usize, u32),
        previous: Option<(usize, u32)>,
        weight: u32,
        foot_tick: Option<u64>,
    },
    InPlace {
        clip: u16,
        joint: u16,
        time: u32,
        fixed_root_rotation: bool,
    },
}

impl<'a> SkinDrawInput<'a> {
    pub(in crate::presenter) fn indexed_key(&self) -> IndexedSkinKey {
        match self.sample {
            SkinSample::Playback(playback, seconds) => IndexedSkinKey::Playback {
                clip: playback.clip,
                blend_to: playback.blend_to,
                blend_weight: playback.blend_weight.to_bits(),
                looping: playback.looping,
                time: (seconds * f64::from(playback.speed)).to_bits(),
            },
            SkinSample::Locomotion(pose, correction) => IndexedSkinKey::Locomotion {
                idle: pose.idle,
                walk: pose.walk,
                idle_time: pose.idle_seconds.to_bits(),
                walk_time: pose.walk_seconds.to_bits(),
                walk_weight: pose.walk_weight.to_bits(),
                foot_tick: correction.map(|correction| correction.tick),
                jump: pose
                    .jump
                    .filter(|sample| sample.weight > 0.0)
                    .map(|sample| {
                        (
                            sample.clip,
                            sample.seconds.to_bits(),
                            sample.weight.to_bits(),
                        )
                    }),
                fall: pose
                    .fall
                    .filter(|sample| sample.weight > 0.0)
                    .map(|sample| {
                        (
                            sample.clip,
                            sample.seconds.to_bits(),
                            sample.weight.to_bits(),
                        )
                    }),
            },
            SkinSample::Machine(pose, correction) => IndexedSkinKey::Machine {
                current: (pose.current.clip, pose.current.seconds.to_bits()),
                previous: pose
                    .previous
                    .map(|clip| (clip.clip, clip.seconds.to_bits())),
                weight: pose.weight.to_bits(),
                foot_tick: correction.map(|correction| correction.tick),
            },
            SkinSample::InPlace {
                clip,
                joint,
                seconds,
                fixed_root_rotation,
            } => IndexedSkinKey::InPlace {
                clip,
                joint,
                time: seconds.to_bits(),
                fixed_root_rotation,
            },
        }
    }

    pub(in crate::presenter) fn indexed_pose(self) -> Result<IndexedSkinPose<'a>> {
        let SkinnedDraw {
            geometry,
            primitives,
            rest_tangents,
            needs_pose_frames,
            indexed,
            ..
        } = self.draw;
        let (vertices, frames) = geometry.sample(self.asset, self.sample, *needs_pose_frames)?;
        Ok(indexed.sample(self.asset, primitives, rest_tangents, vertices, frames))
    }
}

#[derive(Default)]
pub(super) struct IndexedSkinDraw {
    topology: Option<Topology>,
    posed_tangents: Vec<IndexedSkinVertex>,
    reflected_indices: Vec<u32>,
}

#[derive(Default)]
struct Topology {
    primitives: Vec<PrimitiveTopology>,
    vertices: Vec<IndexedSkinVertex>,
    indices: Vec<u32>,
}

struct PrimitiveTopology {
    vertex_start: u32,
    vertices: Range<usize>,
    indices: Range<usize>,
    material: Option<usize>,
    factors: MeshMaterial,
    sidedness: MeshSidedness,
}

pub(in crate::presenter) struct IndexedSkinPose<'a> {
    pub(in crate::presenter) vertices: &'a [MeshVertex],
    asset: &'a SkinAsset,
    topology: &'a Topology,
    posed_tangents: &'a [IndexedSkinVertex],
    indices: &'a [u32],
}

#[derive(Clone, Copy)]
pub(in crate::presenter) struct IndexedSkinVertex {
    pub(in crate::presenter) source: u32,
    pub(in crate::presenter) tangent: [f32; 4],
}

pub(in crate::presenter) struct IndexedSkinPrimitive<'a> {
    pub(in crate::presenter) vertices: &'a [IndexedSkinVertex],
    pub(in crate::presenter) indices: &'a [u32],
    pub(in crate::presenter) material: Option<usize>,
    pub(in crate::presenter) factors: MeshMaterial,
    pub(in crate::presenter) sidedness: MeshSidedness,
    uv_sets: Option<&'a MeshUvSets>,
    vertex_start: u32,
}

impl IndexedSkinPrimitive<'_> {
    pub(in crate::presenter) fn coordinates(
        &self,
        source: u32,
        primary: [f32; 2],
    ) -> MaterialUvVertex {
        material_detail::coordinates(source - self.vertex_start, primary, self.uv_sets)
    }
}

impl IndexedSkinPose<'_> {
    pub(in crate::presenter) fn primitives(
        &self,
    ) -> impl Iterator<Item = IndexedSkinPrimitive<'_>> {
        let surfaces = self.asset.surfaces();
        self.topology
            .primitives
            .iter()
            .enumerate()
            .map(move |(slot, primitive)| {
                let uv_sets =
                    surfaces.and_then(|surfaces| surfaces.primitives[slot].uv_sets.as_ref());
                IndexedSkinPrimitive {
                    vertices: &self.posed_tangents[primitive.vertices.clone()],
                    indices: &self.indices[primitive.indices.clone()],
                    material: primitive.material,
                    factors: primitive.factors,
                    sidedness: primitive.sidedness,
                    uv_sets,
                    vertex_start: primitive.vertex_start,
                }
            })
    }
}

impl IndexedSkinDraw {
    fn sample<'a>(
        &'a mut self,
        asset: &'a SkinAsset,
        prepared: &[Primitive],
        tangents: &[[f32; 4]],
        vertices: &'a [MeshVertex],
        frames: &[SkinTangentFrame],
    ) -> IndexedSkinPose<'a> {
        let topology = self
            .topology
            .get_or_insert_with(|| Topology::new(asset, prepared, tangents));
        let posed_tangents = if tangents.is_empty() {
            &topology.vertices
        } else {
            self.posed_tangents.clear();
            self.posed_tangents
                .extend(topology.vertices.iter().map(|rest| IndexedSkinVertex {
                    source: rest.source,
                    tangent: pose_tangent(rest.tangent, &frames[rest.source as usize]),
                }));
            &self.posed_tangents
        };
        let indices = topology.posed_indices(
            asset.indices(),
            vertices,
            frames,
            &mut self.reflected_indices,
        );
        IndexedSkinPose {
            vertices,
            asset,
            topology,
            posed_tangents,
            indices,
        }
    }
}

impl Topology {
    fn new(asset: &SkinAsset, prepared: &[Primitive], tangents: &[[f32; 4]]) -> Self {
        let mut topology = Self::default();
        if let Some(surfaces) = asset.surfaces() {
            for (source, primitive) in surfaces.primitives.iter().zip(prepared) {
                topology.append(
                    &asset.indices()[primitive.corners.clone()],
                    &tangents[primitive.tangents.clone()],
                    primitive.vertex_start,
                    primitive.material,
                    source.material,
                    source.sidedness,
                );
            }
        } else {
            topology.append(
                asset.indices(),
                &[],
                0,
                None,
                asset.material(),
                MeshSidedness::Legacy,
            );
        }
        topology
    }

    fn append(
        &mut self,
        indices: &[u32],
        tangents: &[[f32; 4]],
        vertex_start: u32,
        material: Option<usize>,
        factors: MeshMaterial,
        sidedness: MeshSidedness,
    ) {
        let vertex_offset = self.vertices.len();
        let index_offset = self.indices.len();
        map_vertices(
            indices,
            tangents,
            |vertex| self.vertices.push(vertex),
            |index| self.indices.push(index),
        );
        self.primitives.push(PrimitiveTopology {
            vertex_start,
            vertices: vertex_offset..self.vertices.len(),
            indices: index_offset..self.indices.len(),
            material,
            factors,
            sidedness,
        });
    }

    fn posed_indices<'a>(
        &'a self,
        source: &[u32],
        vertices: &[MeshVertex],
        frames: &[SkinTangentFrame],
        reflected: &'a mut Vec<u32>,
    ) -> &'a [u32] {
        reflected.clear();
        if frames.iter().any(|frame| frame.orientation < 0.0) {
            for primitive in &self.primitives {
                if primitive.sidedness == MeshSidedness::Legacy {
                    continue;
                }
                let surface = IndexedSurface {
                    vertices,
                    indices: &source[primitive.indices.clone()],
                    material: primitive.factors,
                    sidedness: primitive.sidedness,
                    pose_frames: Some(frames),
                };
                for (face, triangle) in surface.indices.as_chunks::<3>().0.iter().enumerate() {
                    if surface.face_reflected(triangle) {
                        if reflected.is_empty() {
                            reflected.extend_from_slice(&self.indices);
                        }
                        let corner = primitive.indices.start + face * 3;
                        reflected.swap(corner + 1, corner + 2);
                    }
                }
            }
        }
        if reflected.is_empty() {
            &self.indices
        } else {
            reflected
        }
    }
}

fn map_vertices(
    indices: &[u32],
    tangents: &[[f32; 4]],
    mut vertex: impl FnMut(IndexedSkinVertex),
    mut index: impl FnMut(u32),
) -> usize {
    let mut unique = HashMap::new();
    let mut next = 0;
    for (corner, &source) in indices.iter().enumerate() {
        let tangent = tangents.get(corner).copied().unwrap_or([0.0; 4]);
        let bits = tangent.map(|value| if value == 0.0 { 0 } else { value.to_bits() });
        let local = unique.entry((source, bits)).or_insert_with(|| {
            vertex(IndexedSkinVertex { source, tangent });
            let local = next;
            next += 1;
            local
        });
        index(*local);
    }
    next as usize
}

pub(super) fn vertex_count(asset: &SkinAsset) -> usize {
    let Some(surfaces) = asset.surfaces() else {
        return map_vertices(asset.indices(), &[], |_| {}, |_| {});
    };
    let mut vertex_start = 0;
    let mut index_start = 0;
    let mut count = 0;
    let mut tangents = Vec::new();
    for (slot, primitive) in surfaces.primitives.iter().enumerate() {
        let index_end = index_start + primitive.index_count;
        let indices = &asset.indices()[index_start..index_end];
        tangents.clear();
        let material = surfaces.materials.as_ref().and_then(|materials| {
            materials.primitive_materials[slot].map(|slot| &materials.materials[usize::from(slot)])
        });
        if material.is_some_and(|material| {
            material.normal_texture.is_some() && material.normal_scale != 0.0
        }) {
            append_rest_tangents(asset, primitive, vertex_start, indices, &mut tangents);
        }
        count += map_vertices(indices, &tangents, |_| {}, |_| {});
        vertex_start += primitive.vertex_count as u32;
        index_start = index_end;
    }
    count
}

#[cfg(test)]
mod tests {
    use glam::Mat3;

    use super::*;

    #[test]
    fn retained_skin_splits_tangent_seams_and_only_reverses_uniformly_reflected_sided_faces() {
        let left = [1.0, 0.0, 0.0, 1.0];
        let right = [1.0, 0.0, 0.0, -1.0];
        let triangles = [0, 1, 2, 2, 1, 3, 4, 5, 6];
        let mut topology = Topology::default();
        topology.append(
            &triangles[..6],
            &[left, left, left, left, right, right],
            0,
            Some(3),
            MeshMaterial::default(),
            MeshSidedness::Front,
        );
        topology.append(
            &triangles[6..],
            &[],
            4,
            None,
            MeshMaterial::default(),
            MeshSidedness::Legacy,
        );
        let shared = &topology.vertices[topology.primitives[0].vertices.clone()];
        let sources: Vec<_> = shared.iter().map(|vertex| vertex.source).collect();
        assert_eq!(sources, [0, 1, 2, 1, 3]);
        assert_eq!(shared[1].tangent, left);
        assert_eq!(shared[3].tangent, right);
        let vertices = [MeshVertex {
            position: [0.0; 3],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
            color: [1.0; 4],
        }; 7];
        let mut reflected = Vec::new();
        let frames =
            [-1.0, -1.0, -1.0, 1.0, -1.0, -1.0, -1.0].map(|orientation| SkinTangentFrame {
                linear: Mat3::IDENTITY,
                orientation,
            });
        assert_eq!(
            topology.posed_indices(&triangles, &vertices, &frames, &mut reflected),
            [0, 2, 1, 2, 3, 4, 0, 1, 2]
        );
        assert_eq!(
            topology.posed_indices(&triangles, &vertices, &[], &mut reflected),
            [0, 1, 2, 2, 3, 4, 0, 1, 2]
        );
    }
}
