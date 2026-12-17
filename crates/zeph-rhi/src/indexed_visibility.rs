use serde::Serialize;

use crate::{AlphaMode, Draw};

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
            Self::WideIndices => "GPU culling for 32-bit indices is disabled",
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
    pub candidates: usize,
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
    pub prepass_draw_calls: usize,
    pub pipeline_binds: usize,
    pub material_binds: usize,
}

impl IndexedShadeSubmission {
    pub fn record_range(&mut self, draw_calls: usize) {
        self.draw_calls += draw_calls;
        self.submitted_ranges += usize::from(draw_calls != 0);
        self.empty_ranges += usize::from(draw_calls == 0);
    }

    pub fn record_empty_camera(&mut self, draws: &[Draw]) {
        self.empty_ranges += draws
            .iter()
            .filter(|draw| draw.alpha != AlphaMode::Blend)
            .count();
    }
}
