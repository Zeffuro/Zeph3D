use std::rc::Rc;

use anyhow::Result;
use ash::vk;
use zeph_rhi::{
    MeshUploadLayout, MeshUploadStage, Transition, Usage, VisibilityMesh, mesh_upload_plan,
};

use crate::{
    buffer::{BufferMemory, HostBuffer},
    context::Gpu,
};

pub(super) struct MeshBuffer {
    pub(super) source: VisibilityMesh,
    pub(super) buffer: BufferMemory,
    pub(super) layout: MeshUploadLayout,
    pub(super) staging: Option<HostBuffer>,
}

impl MeshBuffer {
    pub(super) fn new(gpu: Rc<Gpu>, source: &VisibilityMesh) -> Result<Self> {
        let vertices = match source.material_vertices() {
            Some(material) => bytemuck::cast_slice(material),
            None => bytemuck::cast_slice(source.vertices()),
        };
        let indices = bytemuck::cast_slice(source.all_indices());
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
            staging: Some(staging),
        })
    }

    pub(super) fn record_upload(&self, device: &ash::Device, cmd: vk::CommandBuffer) {
        let Some(staging) = &self.staging else { return };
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
