use anyhow::Result;
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{
    FullShadowBuffer, INDEXED_SHADOW_TILES, IndexedShadowCasters, IndexedShadowCastersTile,
    IndexedShadowInputs, LightingFrame, LocalShadowUpdate, MAX_LOCAL_SHADOW_FACES,
    ResidentVisibilityInstances, VisibilityGroupRanges, VisibilityView,
};

use super::buffer;
use crate::gpu_errors;

#[derive(Default)]
pub(crate) struct ShadowInstances {
    casters: IndexedShadowCasters,
    compact: [Option<(u64, wgpu::Buffer)>; INDEXED_SHADOW_TILES],
    static_local: [Option<(u64, wgpu::Buffer)>; MAX_LOCAL_SHADOW_FACES],
    resident: Option<(ResidentVisibilityInstances, wgpu::Buffer)>,
    local_update: LocalShadowUpdate,
}

#[derive(Default)]
pub(crate) struct IndexedShadowWork {
    pub tiles: usize,
    pub instances: usize,
}

impl ShadowInstances {
    pub(super) fn release_static_local(&mut self) {
        self.static_local = Default::default();
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        resident: &ResidentVisibilityInstances,
        lighting: &LightingFrame<'_>,
        (camera, local_update): (Option<VisibilityView>, LocalShadowUpdate),
        gpu: bool,
    ) -> Result<IndexedShadowInputs> {
        self.local_update = local_update;
        self.casters
            .prepare_with_local_update(resident, lighting, camera, local_update);
        zeph_profile::scope!("wgpu indexed shadow uploads");
        let mut inputs = IndexedShadowInputs::default();
        let tile_count = if local_update == LocalShadowUpdate::Reuse {
            2
        } else {
            INDEXED_SHADOW_TILES
        };
        for (index, compact) in self.compact[..tile_count].iter_mut().enumerate() {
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
            inputs.record_compact(index, upload_compact(device, queue, compact, tile)?);
        }
        if local_update == LocalShadowUpdate::Seed {
            for (face, compact) in self.static_local.iter_mut().enumerate() {
                if let Some(tile) = self
                    .casters
                    .static_local_tile(face)
                    .filter(|tile| !tile.instances.is_empty())
                {
                    inputs.record_compact(2 + face, upload_compact(device, queue, compact, tile)?);
                }
            }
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
        static_seed: bool,
    ) -> Option<(&'a wgpu::Buffer, u32, Option<&'a VisibilityGroupRanges>)> {
        let (tile, compact) = if static_seed {
            let face = index - 2;
            (
                self.casters.static_local_tile(face)?,
                &self.static_local[face],
            )
        } else {
            (self.casters.tile(index)?, &self.compact[index])
        };
        let count = tile.instances.len() as u32;
        if count == 0 {
            return None;
        }
        let buffer = if tile.all_resident {
            gpu_resident.unwrap_or_else(|| &self.resident.as_ref().unwrap().1)
        } else {
            &compact.as_ref().unwrap().1
        };
        Some((buffer, count, tile.group_ranges))
    }

    pub(super) fn work(&self) -> IndexedShadowWork {
        let mut work = IndexedShadowWork::default();
        let tile_count = if self.local_update == LocalShadowUpdate::Reuse {
            2
        } else {
            INDEXED_SHADOW_TILES
        };
        let moving = (0..tile_count).filter_map(|index| self.casters.tile(index));
        let seed =
            (0..MAX_LOCAL_SHADOW_FACES).filter_map(|face| self.casters.static_local_tile(face));
        for tile in moving.chain(seed) {
            let count = tile.instances.len();
            work.tiles += usize::from(count > 0);
            work.instances += count;
        }
        work
    }
}

fn upload_compact(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    compact: &mut Option<(u64, wgpu::Buffer)>,
    tile: IndexedShadowCastersTile<'_>,
) -> Result<bool> {
    if compact
        .as_ref()
        .is_some_and(|(revision, _)| *revision == tile.revision)
    {
        return Ok(false);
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
    Ok(true)
}
