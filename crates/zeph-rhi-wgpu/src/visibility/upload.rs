use anyhow::{Context, Result};
use wgpu::BufferUsages as Usage;
use zeph_rhi::{MeshUploadLayout, MeshUploadStage, mesh_upload_plan};

use super::buffer;

pub(super) struct MeshBuffers {
    mesh: wgpu::Buffer,
    layout: MeshUploadLayout,
}

impl MeshBuffers {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[u8],
        indices: &[u16],
    ) -> Result<Self> {
        let indices = bytemuck::cast_slice(indices);
        let layout = MeshUploadLayout::new(vertices.len(), indices.len())?;
        let size = layout.allocation_bytes() as u64;
        let mesh = buffer(
            device,
            "Indexed visibility mesh",
            size,
            Usage::COPY_DST | Usage::VERTEX | Usage::INDEX,
        );
        for (stage, _) in mesh_upload_plan().steps() {
            match stage {
                MeshUploadStage::Copy => {
                    let size =
                        wgpu::BufferSize::new(size).expect("nonempty mesh staging allocation");
                    let mut staging = queue
                        .write_buffer_with(&mesh, 0, size)
                        .context("allocate wgpu mesh staging bytes")?;
                    let index_end = vertices.len() + indices.len();
                    staging.slice(..vertices.len()).copy_from_slice(vertices);
                    staging
                        .slice(vertices.len()..index_end)
                        .copy_from_slice(indices);
                    staging
                        .slice(index_end..)
                        .copy_from_slice(&[0; 3][..layout.padding_bytes()]);
                }
                // Queue writes execute before render commands in the next submission.
                MeshUploadStage::Fetch => {}
            }
        }
        Ok(Self { mesh, layout })
    }

    pub(super) fn bind(&self, pass: &mut wgpu::RenderPass<'_>) {
        let index_offset = self.layout.vertex_bytes() as u64;
        let index_end = index_offset + self.layout.index_bytes() as u64;
        pass.set_vertex_buffer(0, self.mesh.slice(..index_offset));
        pass.set_index_buffer(
            self.mesh.slice(index_offset..index_end),
            wgpu::IndexFormat::Uint16,
        );
    }
}
