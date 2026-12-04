use std::{collections::HashMap, ops::Range};

use super::{
    Context, IndexedSkinKey, Mat3, Result, SkinPlacement, SkinPose, Vec3, VertexUpdates,
    VisibilityMesh, ensure,
};

const MAX_POSES: usize = 16;

#[derive(Default)]
pub(super) struct PoseCache {
    poses: HashMap<PoseKey, CachedPose>,
}

#[derive(Eq, Hash, PartialEq)]
pub(super) struct PoseKey {
    // The binding identifies the asset and its primitive materials within the snapshot.
    binding: u32,
    playback: IndexedSkinKey,
    linear: [u32; 9],
}

impl PoseKey {
    pub(super) fn playback(binding: u32, playback: IndexedSkinKey, linear: Mat3) -> Option<Self> {
        matches!(playback, IndexedSkinKey::Playback { .. }).then(|| Self {
            binding,
            playback,
            linear: linear.to_cols_array().map(f32::to_bits),
        })
    }
}

#[derive(Clone)]
pub(super) struct CachedPose {
    vertices: Range<usize>,
    indices: Range<usize>,
    center: Vec3,
    half: f32,
}

impl PoseCache {
    pub(super) fn find(&self, key: &PoseKey) -> Option<CachedPose> {
        self.poses.get(key).cloned()
    }

    pub(super) fn remember(
        &mut self,
        key: PoseKey,
        placement: &SkinPlacement,
        center: Vec3,
        half: f32,
    ) {
        if self.poses.len() < MAX_POSES {
            self.poses.insert(
                key,
                CachedPose {
                    vertices: placement.vertices.clone(),
                    indices: placement.indices.clone(),
                    center,
                    half,
                },
            );
        }
    }
}

impl VertexUpdates {
    pub(super) fn copy_pose(
        &mut self,
        mesh: &VisibilityMesh,
        placement: &SkinPlacement,
        cached: CachedPose,
        key: IndexedSkinKey,
        linear: Mat3,
    ) -> Result<SkinPose> {
        ensure!(
            cached.indices.len() == placement.indices.len()
                && cached.vertices.len() == placement.vertices.len(),
            "incompatible indexed skin spans"
        );
        let indices = mesh
            .wide_indices()
            .context("missing indexed skin indices")?;
        let original = indices
            .get(cached.indices)
            .context("invalid source skin indices")?;
        let current = indices
            .get(placement.indices.clone())
            .context("invalid skin index span")?;
        let offset = placement
            .vertices
            .start
            .checked_sub(cached.vertices.start)
            .context("reused skin must precede its copy")? as u32;
        let posed = original.iter().map(|&index| index + offset);
        if !posed.clone().eq(current.iter().copied()) {
            self.index_updates
                .push((placement.indices.clone(), posed.collect()));
        }
        self.vertices
            .append_from_mesh(mesh, self.end..placement.vertices.start)?;
        self.vertices.copy_sealed_vertices(cached.vertices)?;
        self.end = placement.vertices.end;
        Ok(SkinPose {
            key,
            linear,
            center: cached.center,
            half: cached.half,
        })
    }
}

#[cfg(test)]
mod tests {
    use glam::Mat4;
    use zeph_rhi::VisibilityMaterialVertex;

    use super::*;

    #[test]
    fn reused_skin_copies_vertices_and_updates_the_destination_winding() -> Result<()> {
        let vertex = VisibilityMaterialVertex {
            color: [1.0; 4],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            ..Default::default()
        };
        let old = VisibilityMesh::new_authored(
            vec![vertex; 6],
            vec![0, 1, 2, 3, 5, 4],
            vec![vec![3], vec![3]],
        )?;
        let key = IndexedSkinKey::Playback {
            clip: 0,
            blend_to: None,
            blend_weight: 0,
            looping: false,
            time: 0,
        };
        let linear = Mat3::IDENTITY;
        let center = Vec3::new(0.25, 0.5, 0.0);
        let placement = SkinPlacement {
            binding: 0,
            entity: None,
            vertices: 3..6,
            indices: 3..6,
            materials: vec![0],
            pose: SkinPose {
                key,
                linear,
                center,
                half: 0.5,
            },
        };
        let cached = CachedPose {
            vertices: 0..3,
            indices: 0..3,
            center,
            half: 0.5,
        };
        let mut updates = VertexUpdates {
            end: 3,
            ..Default::default()
        };
        for x in [0.25, 0.5, 0.75] {
            updates.vertices.push(VisibilityMaterialVertex {
                position: [x, 0.0, 0.0],
                uv: [x, 0.0],
                ..vertex
            })?;
        }
        let pose = updates.copy_pose(&old, &placement, cached, key, linear)?;
        assert_eq!(
            pose.bounds(Mat4::from_translation(Vec3::X)),
            [1.25, 0.5, 0.0, 0.5]
        );
        let mesh = updates.finish(&old)?;
        let vertices = mesh.material_vertices().unwrap();
        for (index, x) in [0.25, 0.5, 0.75].into_iter().enumerate() {
            assert_eq!(vertices[index + 3].position, [x, 0.0, 0.0]);
            assert_eq!(vertices[index + 3].uv, [x, 0.0]);
        }
        assert_eq!(mesh.wide_indices().unwrap(), [0, 1, 2, 3, 4, 5]);
        Ok(())
    }
}
