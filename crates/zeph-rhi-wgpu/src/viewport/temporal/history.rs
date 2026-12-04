use std::sync::Arc;

use super::hdr_frame::HdrPose;
use zeph_rhi::{
    Draw, Extent, ResidentVisibilityInstances, VisibilityFrame, VisibilityInstance,
    VisibilityLodView, VisibilityMesh,
};

pub(super) struct Sample {
    pub(super) terrain: Option<super::terrain::TerrainAppearance>,
    pub(super) sprites: Option<Arc<[Draw]>>,
    pub(super) phase: usize,
    pub(super) jitter: [f32; 2],
    pub(super) samples: u8,
    pub(super) visualize_motion: bool,
    pub(super) geometry: Geometry,
}

impl Sample {
    pub(super) fn indexed_pose(&self) -> Option<&IndexedPose> {
        match &self.geometry {
            Geometry::Indexed(pose) => Some(pose),
            _ => None,
        }
    }

    pub(super) fn indexed_basis_count(&self) -> usize {
        match &self.geometry {
            Geometry::Indexed(pose) => pose.basis_count(),
            Geometry::Hdr { pose, .. } => pose.indexed().map_or(0, IndexedPose::basis_count),
            Geometry::Stream(_) => 0,
        }
    }
}

pub(super) enum Geometry {
    Stream(u32),
    Indexed(IndexedPose),
    Hdr {
        pose: Box<HdrPose>,
        reprojection: HdrReprojection,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::viewport) enum HdrReprojection {
    Camera,
    Stream,
    Indexed,
    Mixed,
}

impl HdrReprojection {
    pub(in crate::viewport) fn writes_shade_motion(self) -> bool {
        matches!(self, Self::Indexed | Self::Mixed)
    }
}

pub(super) struct IndexedPose {
    instances: IndexedInstances,
    draws: Arc<[Draw]>,
    pub(super) clip: [[f32; 4]; 4],
    pub(super) eye: [f32; 4],
    lod_extent: Option<Extent>,
}

enum IndexedInstances {
    Cubes(Arc<[VisibilityInstance]>),
    Mesh(VisibilityMesh, ResidentVisibilityInstances),
}

impl IndexedPose {
    fn basis_count(&self) -> usize {
        match &self.instances {
            IndexedInstances::Mesh(_, slots) => slots.bases().len(),
            IndexedInstances::Cubes(_) => 0,
        }
    }

    pub(super) fn new(batch: VisibilityFrame<'_>, draws: &[Draw], previous: Option<&Self>) -> Self {
        let instances =
            if let Some((mesh, instances)) = batch.mesh().zip(batch.resident_instances()) {
                IndexedInstances::Mesh(mesh.clone(), instances.clone())
            } else {
                let current = batch.instances();
                let reused = previous.and_then(|pose| {
                    let IndexedInstances::Cubes(old) = &pose.instances else {
                        return None;
                    };
                    (bytemuck::cast_slice::<_, u8>(old) == bytemuck::cast_slice::<_, u8>(current))
                        .then(|| old.clone())
                });
                IndexedInstances::Cubes(reused.unwrap_or_else(|| Arc::from(current)))
            };
        let draws = previous
            .filter(|pose| pose.draws.as_ref() == draws)
            .map_or_else(|| Arc::from(draws), |pose| pose.draws.clone());
        Self {
            instances,
            draws,
            clip: *batch.view.clip_from_world(),
            eye: *batch.view.eye(),
            lod_extent: batch.lod_view().map(VisibilityLodView::extent),
        }
    }

    pub(super) fn same_geometry(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.draws, &other.draws)
            && match (&self.instances, &other.instances) {
                (IndexedInstances::Cubes(a), IndexedInstances::Cubes(b)) => Arc::ptr_eq(a, b),
                (IndexedInstances::Mesh(a_mesh, a), IndexedInstances::Mesh(b_mesh, b)) => {
                    a_mesh.same_allocation(b_mesh) && a.same_allocation(b)
                }
                _ => false,
            }
    }

    pub(super) fn lod_view(&self) -> Option<VisibilityLodView> {
        self.lod_extent
            .map(|extent| VisibilityLodView::from_clip(self.clip, extent))
    }

    pub(super) fn has_camera_distances(&self) -> bool {
        matches!(&self.instances, IndexedInstances::Mesh(_, slots) if slots.has_camera_distances())
    }

    pub(super) fn moving_slots_from<'a>(
        &self,
        previous: &'a Self,
    ) -> Option<&'a ResidentVisibilityInstances> {
        self.slots_from(previous, false)
    }

    pub(super) fn slots_from<'a>(
        &self,
        previous: &'a Self,
        allow_static: bool,
    ) -> Option<&'a ResidentVisibilityInstances> {
        if !Arc::ptr_eq(&self.draws, &previous.draws)
            || self.lod_extent.is_some() != previous.lod_extent.is_some()
        {
            return None;
        }
        match (&self.instances, &previous.instances) {
            (IndexedInstances::Mesh(mesh, slots), IndexedInstances::Mesh(old_mesh, old_slots))
                if mesh.same_allocation(old_mesh)
                    && slots.same_active_slots(old_slots)
                    && (allow_static && slots.same_allocation(old_slots)
                        || slots.same_motion_slots(old_slots)
                        || mesh.wide_indices().is_some()
                            && slots.has_camera_distances()
                                == old_slots.has_camera_distances()
                            && (slots.same_motion_layout(old_slots)
                                || slots.shares_authored_slot_order(old_slots))
                        || slots.has_camera_distances() && slots.same_allocation(old_slots)) =>
            {
                Some(old_slots)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{VisibilityMaterialVertex, VisibilityView};

    #[test]
    fn indexed_history_reseeds_on_hide_and_reveal() -> anyhow::Result<()> {
        let vertex = VisibilityMaterialVertex {
            color: [1.0; 4],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            ..Default::default()
        };
        let mesh = VisibilityMesh::new_authored(vec![vertex; 3], vec![0, 1, 2], vec![vec![3]])?;
        let instance = VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.5, 0.1],
            color: [1.0; 4],
        };
        let base = ResidentVisibilityInstances::new_partitioned_authored_groups(
            vec![vec![instance]],
            [0],
        )?;
        let hidden = base.with_inactive_slots(&[0])?;
        let restored = hidden.with_inactive_slots(&[])?;
        let view = VisibilityView::new(glam::Mat4::IDENTITY.to_cols_array_2d())?;
        let pose = |instances, previous| {
            IndexedPose::new(
                VisibilityFrame::with_mesh(view, &mesh, instances),
                &[],
                previous,
            )
        };
        let first = pose(&base, None);
        let hidden_pose = pose(&hidden, Some(&first));
        assert!(!hidden_pose.same_geometry(&first));
        assert!(hidden_pose.moving_slots_from(&first).is_none());
        let held = pose(&hidden, Some(&hidden_pose));
        assert!(held.same_geometry(&hidden_pose));
        assert!(held.moving_slots_from(&hidden_pose).is_some());
        let revealed = pose(&restored, Some(&held));
        assert!(!revealed.same_geometry(&held));
        assert!(revealed.moving_slots_from(&held).is_none());
        Ok(())
    }

    #[test]
    fn indexed_history_keeps_the_previous_distance_anchor_for_a_moving_slot() -> anyhow::Result<()>
    {
        let vertex = VisibilityMaterialVertex {
            color: [1.0; 4],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            ..Default::default()
        };
        let mesh = VisibilityMesh::new_authored(vec![vertex; 3], vec![0, 1, 2], vec![vec![3]])?;
        let instance = VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.5, 0.1],
            color: [1.0; 4],
        };
        let base = ResidentVisibilityInstances::new_partitioned_authored_groups(
            vec![vec![instance]],
            [0],
        )?
        .with_camera_distances(vec![Some(1.0)])?;
        let moved = base.with_moved_rest_instances(vec![VisibilityInstance {
            center_half_size: [2.0, 0.0, 0.5, 0.1],
            ..instance
        }])?;
        let old_eye = [0.0, 0.0, 0.5, 1.0];
        let view = VisibilityView::with_eye(glam::Mat4::IDENTITY.to_cols_array_2d(), old_eye)?;
        let prior = IndexedPose::new(VisibilityFrame::with_mesh(view, &mesh, &base), &[], None);
        let next = IndexedPose::new(
            VisibilityFrame::with_mesh(view, &mesh, &moved),
            &[],
            Some(&prior),
        );
        assert!(!moved.same_motion_slots(&base));
        assert!(!moved.camera_distance_visible(0, &old_eye));
        assert!(
            next.moving_slots_from(&prior)
                .unwrap()
                .camera_distance_visible(0, &old_eye)
        );
        Ok(())
    }
}
