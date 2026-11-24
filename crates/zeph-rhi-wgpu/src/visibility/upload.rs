use anyhow::{Context, Result, ensure};
use wgpu::BufferUsages as Usage;
use zeph_rhi::{MeshUploadLayout, MeshUploadStage, mesh_upload_plan};

use super::buffer;

pub(super) struct MeshBuffers {
    mesh: wgpu::Buffer,
    layout: MeshUploadLayout,
    index_format: wgpu::IndexFormat,
}

pub(crate) struct RayMesh<'a> {
    pub buffer: &'a wgpu::Buffer,
    pub first_index: u32,
}

impl MeshBuffers {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[u8],
        indices: &[u8],
        index_format: wgpu::IndexFormat,
        ray_shadows: bool,
    ) -> Result<Self> {
        let layout = MeshUploadLayout::new(vertices.len(), indices.len())?;
        let size = layout.allocation_bytes() as u64;
        ensure!(
            size <= device.limits().max_buffer_size,
            "indexed mesh requires {size} bytes, above the wgpu device buffer limit"
        );
        let mut usage = Usage::COPY_DST | Usage::VERTEX | Usage::INDEX;
        if ray_shadows && index_format == wgpu::IndexFormat::Uint32 {
            usage |= Usage::BLAS_INPUT;
        }
        let mesh = buffer(device, "Indexed visibility mesh", size, usage);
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
        Ok(Self {
            mesh,
            layout,
            index_format,
        })
    }

    pub(super) fn bind(&self, pass: &mut wgpu::RenderPass<'_>) {
        let index_offset = self.layout.vertex_bytes() as u64;
        let index_end = index_offset + self.layout.index_bytes() as u64;
        pass.set_vertex_buffer(0, self.mesh.slice(..index_offset));
        pass.set_index_buffer(self.mesh.slice(index_offset..index_end), self.index_format);
    }

    pub(super) fn ray_mesh(&self) -> Option<RayMesh<'_>> {
        self.mesh
            .usage()
            .contains(Usage::BLAS_INPUT)
            .then(|| RayMesh {
                buffer: &self.mesh,
                first_index: (self.layout.vertex_bytes() / size_of::<u32>()) as u32,
            })
    }
}
