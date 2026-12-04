use std::rc::Rc;

use anyhow::Result;
use ash::vk;
use zeph_rhi::{
    MeshUploadLayout, MeshUploadStage, Transition, Usage, VisibilityMaterialVertex, VisibilityMesh,
    mesh_upload_plan,
};

use crate::{
    buffer::{BufferMemory, HostBuffer},
    context::Gpu,
};

pub(super) struct MeshBuffer {
    pub(super) source: VisibilityMesh,
    pub(super) buffer: BufferMemory,
    pub(super) layout: MeshUploadLayout,
    upload: Option<MeshUpload>,
}

enum MeshUpload {
    Full(HostBuffer),
    VertexPatch {
        staging: HostBuffer,
        regions: Vec<vk::BufferCopy>,
    },
}

impl MeshUpload {
    fn into_staging(self) -> HostBuffer {
        match self {
            Self::Full(staging) | Self::VertexPatch { staging, .. } => staging,
        }
    }
}

const MATERIAL_VERTEX_BYTES: usize = size_of::<VisibilityMaterialVertex>();
const MAX_PATCH_REGIONS: usize = 32;

impl MeshBuffer {
    pub(super) fn prepare(
        cached: &mut Option<Self>,
        gpu: &Rc<Gpu>,
        mesh: &VisibilityMesh,
    ) -> Result<()> {
        if let Some(buffer) = cached
            && buffer.try_update(gpu, mesh)?
        {
            return Ok(());
        }
        *cached = Some(Self::new(gpu.clone(), mesh)?);
        Ok(())
    }

    fn new(gpu: Rc<Gpu>, source: &VisibilityMesh) -> Result<Self> {
        let vertices = match source.material_vertices() {
            Some(material) => bytemuck::cast_slice(material),
            None => bytemuck::cast_slice(source.vertices()),
        };
        let indices = source.index_bytes();
        let layout = MeshUploadLayout::new(vertices.len(), indices.len())?;
        let size = layout.allocation_bytes();
        let staging = HostBuffer::new(
            gpu.clone(),
            size,
            vk::BufferUsageFlags::TRANSFER_SRC,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        staging.write(&[vertices, indices, &[0; 3][..layout.padding_bytes()]])?;
        let buffer = BufferMemory::new(
            gpu,
            size,
            vk::BufferUsageFlags::TRANSFER_DST
                | vk::BufferUsageFlags::VERTEX_BUFFER
                | vk::BufferUsageFlags::INDEX_BUFFER,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
            vk::MemoryPropertyFlags::empty(),
        )?;
        Ok(Self {
            source: source.clone(),
            buffer,
            layout,
            upload: Some(MeshUpload::Full(staging)),
        })
    }

    fn try_update(&mut self, gpu: &Rc<Gpu>, source: &VisibilityMesh) -> Result<bool> {
        if self.source.same_allocation(source) {
            return Ok(true);
        }
        // A pending upload has not established the source mesh in device memory.
        if self.upload.is_some() {
            return Ok(false);
        }
        let Some(writes) = vertex_patch_writes(self.layout, &self.source, source) else {
            return Ok(false);
        };
        if !writes.is_empty() {
            let mut size = 0;
            let mut regions = Vec::with_capacity(writes.len());
            let mut parts = Vec::with_capacity(writes.len());
            for (offset, bytes) in writes {
                regions.push(
                    vk::BufferCopy::default()
                        .src_offset(size as u64)
                        .dst_offset(offset as u64)
                        .size(bytes.len() as u64),
                );
                parts.push(bytes);
                size += bytes.len();
            }
            let staging = HostBuffer::new(
                gpu.clone(),
                size,
                vk::BufferUsageFlags::TRANSFER_SRC,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            staging.write(&parts)?;
            self.upload = Some(MeshUpload::VertexPatch { staging, regions });
        }
        self.source = source.clone();
        Ok(true)
    }

    pub(super) fn take_staging(&mut self) -> Option<HostBuffer> {
        self.upload.take().map(MeshUpload::into_staging)
    }

    pub(super) fn record_upload(&self, device: &ash::Device, cmd: vk::CommandBuffer) {
        let staging = match &self.upload {
            None => return,
            Some(MeshUpload::VertexPatch { staging, regions }) => {
                self.record_patch(device, cmd, staging, regions);
                return;
            }
            Some(MeshUpload::Full(staging)) => staging,
        };
        for (stage, transitions) in mesh_upload_plan().steps() {
            match stage {
                MeshUploadStage::Copy => unsafe {
                    // Queue submission makes the flushed host writes available to the copy.
                    device.cmd_copy_buffer(
                        cmd,
                        staging.handle(),
                        self.buffer.handle,
                        &[vk::BufferCopy::default().size(self.buffer.size as u64)],
                    );
                },
                MeshUploadStage::Fetch => {
                    let [vertices, indices] = transitions else {
                        unreachable!("mesh fetch requires both buffer transitions")
                    };
                    let barriers = [self.fetch_barrier(vertices), self.fetch_barrier(indices)];
                    unsafe {
                        device.cmd_pipeline_barrier2(
                            cmd,
                            &vk::DependencyInfo::default().buffer_memory_barriers(&barriers),
                        )
                    };
                }
            }
        }
    }

    fn record_patch(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        staging: &HostBuffer,
        regions: &[vk::BufferCopy],
    ) {
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};

        let vertices = vk::BufferMemoryBarrier2::default()
            .buffer(self.buffer.handle)
            .size(self.layout.vertex_bytes() as u64)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        let before = vertices
            .src_stage_mask(Stage::VERTEX_ATTRIBUTE_INPUT | Stage::COPY)
            .src_access_mask(Access::TRANSFER_WRITE)
            .dst_stage_mask(Stage::COPY)
            .dst_access_mask(Access::TRANSFER_WRITE);
        let after = vertices
            .src_stage_mask(Stage::COPY)
            .src_access_mask(Access::TRANSFER_WRITE)
            .dst_stage_mask(Stage::VERTEX_ATTRIBUTE_INPUT)
            .dst_access_mask(Access::VERTEX_ATTRIBUTE_READ);
        unsafe {
            device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().buffer_memory_barriers(&[before]),
            );
            device.cmd_copy_buffer(cmd, staging.handle(), self.buffer.handle, regions);
            device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().buffer_memory_barriers(&[after]),
            );
        }
    }

    fn fetch_barrier(&self, transition: &Transition) -> vk::BufferMemoryBarrier2<'static> {
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};

        assert_eq!(transition.before, Some(Usage::TransferDestination));
        let (offset, size, stage, access) = match transition.after {
            Usage::Vertex => (
                0,
                self.layout.vertex_bytes(),
                Stage::VERTEX_ATTRIBUTE_INPUT,
                Access::VERTEX_ATTRIBUTE_READ,
            ),
            Usage::Index => (
                self.layout.vertex_bytes(),
                self.layout.index_bytes(),
                Stage::INDEX_INPUT,
                Access::INDEX_READ,
            ),
            _ => unreachable!("unsupported indexed mesh fetch usage"),
        };
        vk::BufferMemoryBarrier2::default()
            .buffer(self.buffer.handle)
            .offset(offset as u64)
            .size(size as u64)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .src_stage_mask(Stage::COPY)
            .src_access_mask(Access::TRANSFER_WRITE)
            .dst_stage_mask(stage)
            .dst_access_mask(access)
    }
}

fn vertex_patch_writes<'a>(
    layout: MeshUploadLayout,
    previous: &VisibilityMesh,
    source: &'a VisibilityMesh,
) -> Option<Vec<(usize, &'a [u8])>> {
    let vertex_count = source.material_vertex_count()?;
    let indices = source.wide_indices()?;
    if layout.vertex_bytes() != vertex_count * MATERIAL_VERTEX_BYTES
        || !std::ptr::eq(indices, previous.wide_indices()?)
    {
        return None;
    }
    let mut retained = source
        .authored_vertex_copies(previous)?
        .iter()
        .filter(|copy| copy.source.start == copy.destination)
        .peekable();
    retained.peek()?;

    let mut writes = Vec::new();
    let mut end = 0;
    for next in retained
        .map(|copy| copy.source.clone())
        .chain(std::iter::once(vertex_count..vertex_count))
    {
        source.visit_material_vertex_chunks(end..next.start, |start, chunk| {
            writes.push((start * MATERIAL_VERTEX_BYTES, bytemuck::cast_slice(chunk)));
        })?;
        if writes.len() > MAX_PATCH_REGIONS {
            return None;
        }
        end = next.end;
    }
    Some(writes)
}
