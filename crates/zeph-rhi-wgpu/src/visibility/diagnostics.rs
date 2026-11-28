use serde::Serialize;
use zeph_rhi::{AlphaMode, Draw, Frame, VisibilityFrame};

use crate::RenderDevice;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityComputeLimit {
    DeviceSupport,
    InstanceCapacity,
    WideIndices,
    BatchLayout,
    DrawCount,
    BlendOnly,
}

impl VisibilityComputeLimit {
    pub fn label(self) -> &'static str {
        match self {
            Self::DeviceSupport => "GPU culling is unavailable on this device",
            Self::InstanceCapacity => "Instance count exceeds the GPU culling limit",
            Self::WideIndices => "GPU culling does not support 32-bit indices",
            Self::BatchLayout => {
                "The GPU culling path cannot process this batch layout on this device"
            }
            Self::DrawCount => "Draw ranges and LODs exceed the GPU culling limit",
            Self::BlendOnly => "The batch contains only blended geometry",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct IndexedVisibility {
    pub geometry_groups: usize,
    pub draw_ranges: usize,
    pub index_bits: u8,
    pub cpu_fallback: Option<VisibilityComputeLimit>,
    pub cpu_visible_instances: Option<usize>,
    pub mesh_upload_bytes: usize,
    pub mesh_copy_bytes: usize,
    pub hdr_camera_shade: Option<IndexedShadeSubmission>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct IndexedShadeSubmission {
    pub submitted_ranges: usize,
    pub empty_ranges: usize,
    pub draw_calls: usize,
    pub pipeline_binds: usize,
    pub material_binds: usize,
}

impl IndexedShadeSubmission {
    pub(crate) fn record_range(&mut self, draw_calls: usize) {
        self.draw_calls += draw_calls;
        self.submitted_ranges += usize::from(draw_calls != 0);
        self.empty_ranges += usize::from(draw_calls == 0);
    }

    pub(crate) fn record_empty_camera(&mut self, draws: &[Draw]) {
        self.empty_ranges += draws
            .iter()
            .filter(|draw| draw.alpha != AlphaMode::Blend)
            .count();
    }
}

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
