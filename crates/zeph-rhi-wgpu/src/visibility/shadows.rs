use anyhow::Result;
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{
    FullShadowBuffer, INDEXED_SHADOW_TILES, IndexedShadowCasters, IndexedShadowInputs,
    LightingFrame, ResidentVisibilityInstances, VisibilityGroupRanges,
};

use super::buffer;
use crate::gpu_errors;

#[derive(Default)]
pub(crate) struct ShadowInstances {
    casters: IndexedShadowCasters,
    compact: [Option<(u64, wgpu::Buffer)>; INDEXED_SHADOW_TILES],
    resident: Option<(ResidentVisibilityInstances, wgpu::Buffer)>,
}

#[derive(Default)]
pub(crate) struct IndexedShadowWork {
    pub tiles: usize,
    pub instances: usize,
}

impl ShadowInstances {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        resident: &ResidentVisibilityInstances,
        lighting: &LightingFrame<'_>,
        gpu: bool,
    ) -> Result<IndexedShadowInputs> {
        self.casters.prepare(resident, lighting);
        zeph_profile::scope!("wgpu indexed shadow uploads");
        let mut inputs = IndexedShadowInputs::default();
        for (index, compact) in self.compact.iter_mut().enumerate() {
            let Some(tile) = self
                .casters
                .tile(index)
                .filter(|tile| !tile.instances.is_empty())
            else {
                continue;
            };
            if tile.all_resident {
                inputs.record_full(index);
                continue;
            }
            if compact
                .as_ref()
                .is_some_and(|(revision, _)| *revision == tile.revision)
            {
                inputs.record_compact(index, false);
                continue;
            }
            let bytes = bytemuck::cast_slice(tile.instances);
            let size = bytes.len() as u64;
            let reuse = compact.as_ref().filter(|(_, buffer)| buffer.size() >= size);
            let replacement = gpu_errors(device, "uploading indexed HDR shadow tile", || {
                if let Some((_, buffer)) = reuse {
                    queue.write_buffer(buffer, 0, bytes);
                    return None;
                }
                let buffer = buffer(
                    device,
                    "Indexed HDR shadow tile",
                    size,
                    Usage::VERTEX | Usage::COPY_DST,
                );
                queue.write_buffer(&buffer, 0, bytes);
                Some(buffer)
            })?;
            if let Some(buffer) = replacement {
                *compact = Some((tile.revision, buffer));
            } else {
                compact.as_mut().unwrap().0 = tile.revision;
            }
            inputs.record_compact(index, true);
        }
        if !inputs.uses_full() {
            return Ok(inputs);
        }
        inputs.full = if gpu {
            FullShadowBuffer::Candidates
        } else if self
            .resident
            .as_ref()
            .is_some_and(|(current, _)| current.same_allocation(resident))
        {
            FullShadowBuffer::Resident
        } else {
            let buffer = gpu_errors(device, "uploading indexed HDR shadow instances", || {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Indexed HDR shadow instances"),
                    contents: bytemuck::cast_slice(resident.as_slice()),
                    usage: Usage::VERTEX,
                })
            })?;
            self.resident = Some((resident.clone(), buffer));
            FullShadowBuffer::Upload
        };
        Ok(inputs)
    }

    pub(crate) fn draw_buffer<'a>(
        &'a self,
        index: usize,
        gpu_resident: Option<&'a wgpu::Buffer>,
    ) -> Option<(&'a wgpu::Buffer, u32, Option<&'a VisibilityGroupRanges>)> {
        let tile = self.casters.tile(index)?;
        let count = tile.instances.len() as u32;
        if count == 0 {
            return None;
        }
        let buffer = if tile.all_resident {
            gpu_resident.unwrap_or_else(|| &self.resident.as_ref().unwrap().1)
        } else {
            &self.compact[index].as_ref().unwrap().1
        };
        Some((buffer, count, tile.group_ranges))
    }

    pub(super) fn work(&self) -> IndexedShadowWork {
        let mut work = IndexedShadowWork::default();
        for index in 0..INDEXED_SHADOW_TILES {
            if let Some(tile) = self.casters.tile(index) {
                let count = tile.instances.len();
                work.tiles += usize::from(count > 0);
                work.instances += count;
            }
        }
        work
    }
}
