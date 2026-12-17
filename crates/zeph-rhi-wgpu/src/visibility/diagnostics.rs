use zeph_rhi::{Frame, VisibilityFrame};
pub use zeph_rhi::{IndexedShadeSubmission, IndexedVisibility, VisibilityComputeLimit};

use crate::RenderDevice;

impl RenderDevice {
    pub(crate) fn visibility_compute_limit(
        &self,
        batch: VisibilityFrame<'_>,
        frame: Frame<'_>,
    ) -> Option<VisibilityComputeLimit> {
        let capacity = self.visibility_capacity();
        if capacity == 0 {
            Some(VisibilityComputeLimit::DeviceSupport)
        } else if batch.instance_count() > capacity {
            Some(VisibilityComputeLimit::InstanceCapacity)
        } else if !self.visibility.wide_culling && super::authored_cull::wide(batch) {
            Some(VisibilityComputeLimit::WideIndices)
        } else {
            super::compute_batch_limit(&self.device, batch, frame.draws)
        }
    }

    pub(crate) fn indexed_visibility(
        &self,
        frame: Frame<'_>,
        hdr_camera_shade: Option<IndexedShadeSubmission>,
    ) -> Option<IndexedVisibility> {
        let batch = frame.visibility?;
        let groups = batch
            .resident_instances()
            .map_or(0, |instances| instances.group_ends().len());
        let cpu_fallback = self.visibility_compute_limit(batch, frame);
        Some(IndexedVisibility {
            candidates: batch.instance_count(),
            geometry_groups: groups.max(1),
            draw_ranges: frame.draws.len().max(1),
            index_bits: if batch
                .mesh()
                .is_some_and(|mesh| mesh.wide_indices().is_some())
            {
                32
            } else {
                16
            },
            cpu_fallback,
            cpu_visible_instances: self
                .visibility
                .direct
                .as_ref()
                .filter(|_| cpu_fallback.is_some() && super::has_solid_ranges(frame.draws))
                .map(|direct| direct.visible.len()),
            mesh_upload_bytes: self.visibility.mesh_upload_bytes,
            mesh_copy_bytes: self.visibility.mesh_copy_bytes,
            hdr_camera_shade,
        })
    }
}
