use zeph_rhi::AuthoredVertexCopy;

use super::{
    MATERIAL_VERTEX_BYTES, MeshBuffers, MeshUploadLayout, Result, Usage, VisibilityMesh,
    vertex_gap_writes,
};

const MIN_RESIDENT_COPY_BYTES: usize = 1024 * 1024;

pub(super) struct MeshResize<'a> {
    layout: MeshUploadLayout,
    copies: &'a [AuthoredVertexCopy],
    writes: Vec<(usize, &'a [u8])>,
}

impl<'a> MeshResize<'a> {
    pub(super) fn new(
        buffers: &MeshBuffers,
        previous: &VisibilityMesh,
        mesh: &'a VisibilityMesh,
    ) -> Option<Self> {
        if buffers.index_format != wgpu::IndexFormat::Uint32
            || !buffers.mesh.usage().contains(Usage::COPY_SRC)
        {
            return None;
        }
        let copies = mesh.authored_vertex_copies(previous)?;
        let vertex_count = mesh.material_vertex_count()?;
        let vertex_bytes = vertex_count * MATERIAL_VERTEX_BYTES;
        let index_bytes: &[u8] = bytemuck::cast_slice(mesh.wide_indices()?);
        let layout = MeshUploadLayout::new(vertex_bytes, index_bytes.len()).ok()?;
        if buffers.layout.vertex_bytes() == vertex_bytes
            && buffers.layout.index_bytes() == index_bytes.len()
        {
            return None;
        }
        let copied =
            copies.iter().map(|copy| copy.source.len()).sum::<usize>() * MATERIAL_VERTEX_BYTES;
        if copied < MIN_RESIDENT_COPY_BYTES.max(layout.allocation_bytes() / 2) {
            return None;
        }
        let covered = copies
            .iter()
            .map(|copy| copy.destination..copy.destination + copy.source.len());
        let mut writes = vertex_gap_writes(mesh, vertex_count, covered)?;
        // Moved groups may have rebased indices even when their vertex bytes are unchanged.
        writes.push((vertex_bytes, index_bytes));
        Some(Self {
            layout,
            copies,
            writes,
        })
    }

    pub(super) fn upload_bytes(&self) -> usize {
        self.writes.iter().map(|(_, data)| data.len()).sum()
    }

    pub(super) fn copy_bytes(&self) -> usize {
        self.copies
            .iter()
            .map(|copy| copy.source.len())
            .sum::<usize>()
            * MATERIAL_VERTEX_BYTES
    }

    pub(super) fn upload(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        previous: &MeshBuffers,
    ) -> Result<MeshBuffers> {
        let next = MeshBuffers::allocate(device, self.layout, wgpu::IndexFormat::Uint32, false)?;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Copy resident indexed vertices"),
        });
        for copy in self.copies {
            encoder.copy_buffer_to_buffer(
                &previous.mesh,
                (copy.source.start * MATERIAL_VERTEX_BYTES) as u64,
                &next.mesh,
                (copy.destination * MATERIAL_VERTEX_BYTES) as u64,
                (copy.source.len() * MATERIAL_VERTEX_BYTES) as u64,
            );
        }
        for (offset, data) in self.writes {
            queue.write_buffer(&next.mesh, offset as u64, data);
        }
        // Queue writes fill the gaps before these copies and complete before the next draw.
        queue.submit([encoder.finish()]);
        Ok(next)
    }
}
