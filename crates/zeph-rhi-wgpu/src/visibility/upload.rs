use std::ops::Range;

use anyhow::{Context, Result, ensure};
use wgpu::BufferUsages as Usage;
use zeph_rhi::{
    MeshUploadLayout, MeshUploadStage, VISIBILITY_INDICES, VISIBILITY_VERTICES,
    VisibilityMaterialVertex, VisibilityMesh, mesh_upload_plan,
};

use super::{MaterialPacking, Visibility, buffer};
use crate::gpu_errors;

const INDEX_COMPARE_BYTES: usize = 64 * 1024;
const MAX_PATCH_WRITES: usize = 32;
const MATERIAL_VERTEX_BYTES: usize = size_of::<VisibilityMaterialVertex>();

mod depth;
mod resize;
use resize::MeshResize;

#[cfg(test)]
mod tests;

pub(super) struct MeshBuffers {
    shadow: depth::ShadowVertices,
    mesh: wgpu::Buffer,
    layout: MeshUploadLayout,
    index_format: wgpu::IndexFormat,
    packing: Option<MaterialPacking>,
}

enum VertexUpload<'a> {
    Plain(&'a [u8]),
    Material {
        chunks: Vec<&'a [VisibilityMaterialVertex]>,
        packing: Option<MaterialPacking>,
    },
}

impl VertexUpload<'_> {
    fn write(&self, mut write: impl FnMut(&[u8])) {
        let (chunks, packing) = match self {
            Self::Plain(bytes) => return write(bytes),
            Self::Material { chunks, packing } => (chunks, packing.unwrap_or_default()),
        };
        let mut scratch = Vec::new();
        for &chunk in chunks {
            if packing != MaterialPacking::default() {
                for block in chunk.chunks(4096) {
                    packing.encode(block, &mut scratch);
                    write(&scratch);
                }
            } else {
                write(bytemuck::cast_slice(chunk));
            }
        }
    }
}

pub(crate) struct RayMesh<'a> {
    pub buffer: &'a wgpu::Buffer,
    pub first_index: u32,
}

impl MeshBuffers {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: VertexUpload<'_>,
        indices: &[u8],
        index_format: wgpu::IndexFormat,
        ray_shadows: bool,
    ) -> Result<Self> {
        let (vertex_bytes, packing) = match &vertices {
            VertexUpload::Plain(bytes) => (bytes.len(), None),
            VertexUpload::Material { chunks, packing } => {
                let count = chunks.iter().map(|chunk| chunk.len()).sum::<usize>();
                let stride = packing.map_or(MATERIAL_VERTEX_BYTES, |p| p.layout().stride);
                (count * stride, *packing)
            }
        };
        let layout = MeshUploadLayout::new(vertex_bytes, indices.len())?;
        let mut buffers = Self::allocate(device, layout, index_format, ray_shadows)?;
        buffers.packing = packing;
        for (stage, _) in mesh_upload_plan().steps() {
            match stage {
                MeshUploadStage::Copy => {
                    let size = wgpu::BufferSize::new(layout.allocation_bytes() as u64)
                        .expect("nonempty mesh staging allocation");
                    let mut staging = queue
                        .write_buffer_with(&buffers.mesh, 0, size)
                        .context("allocate wgpu mesh staging bytes")?;
                    let mut offset = 0;
                    vertices.write(|chunk| {
                        let end = offset + chunk.len();
                        staging.slice(offset..end).copy_from_slice(chunk);
                        offset = end;
                    });
                    debug_assert_eq!(offset, vertex_bytes);
                    let index_end = vertex_bytes + indices.len();
                    staging
                        .slice(vertex_bytes..index_end)
                        .copy_from_slice(indices);
                    staging
                        .slice(index_end..)
                        .copy_from_slice(&[0; 3][..layout.padding_bytes()]);
                }
                // Queue writes execute before render commands in the next submission.
                MeshUploadStage::Fetch => {}
            }
        }
        Ok(buffers)
    }

    fn allocate(
        device: &wgpu::Device,
        layout: MeshUploadLayout,
        index_format: wgpu::IndexFormat,
        ray_shadows: bool,
    ) -> Result<Self> {
        let size = layout.allocation_bytes() as u64;
        ensure!(
            size <= device.limits().max_buffer_size,
            "indexed mesh requires {size} bytes, above the wgpu device buffer limit"
        );
        let mut usage = Usage::COPY_DST | Usage::VERTEX | Usage::INDEX;
        if index_format == wgpu::IndexFormat::Uint32 {
            usage |= if ray_shadows {
                Usage::BLAS_INPUT
            } else {
                Usage::COPY_SRC
            };
        }
        Ok(Self {
            shadow: depth::ShadowVertices::Original,
            mesh: buffer(device, "Indexed visibility mesh", size, usage),
            layout,
            index_format,
            packing: None,
        })
    }

    pub(super) fn bind(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_vertex_buffer(0, self.mesh.slice(..self.layout.vertex_bytes() as u64));
        self.bind_indices(pass);
    }

    fn bind_indices(&self, pass: &mut wgpu::RenderPass<'_>) {
        let index_offset = self.layout.vertex_bytes() as u64;
        let index_end = index_offset + self.layout.index_bytes() as u64;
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

impl Visibility {
    pub(crate) fn material_packing(&self, batch: zeph_rhi::VisibilityFrame<'_>) -> MaterialPacking {
        self.geometry(batch).packing.unwrap_or_default()
    }

    pub(super) fn prepare_mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: Option<&VisibilityMesh>,
        hdr: bool,
    ) -> Result<()> {
        self.mesh_upload_bytes = 0;
        self.mesh_copy_bytes = 0;
        let Some(mesh) = mesh else {
            if self.cube.is_none() {
                let buffers = gpu_errors(device, "uploading indexed visibility cube", || {
                    MeshBuffers::new(
                        device,
                        queue,
                        VertexUpload::Plain(bytemuck::cast_slice(&VISIBILITY_VERTICES)),
                        bytemuck::cast_slice(&VISIBILITY_INDICES),
                        wgpu::IndexFormat::Uint16,
                        false,
                    )
                })??;
                self.mesh_upload_bytes = buffers.layout.allocation_bytes();
                self.cube = Some(buffers);
            }
            return Ok(());
        };
        let compact = self.compact_vertices && hdr && mesh.material_vertex_count().is_some();
        let mut edited = false;
        if let Some((previous, buffers)) = &mut self.mesh {
            if previous.same_allocation(mesh) && compact == buffers.packing.is_some() {
                return Ok(());
            }
            // Return edited meshes to the native stride for patch and relocation uploads.
            edited = mesh.authored_vertex_copies(previous).is_some();
            // Ray geometry can retain the backing allocation for acceleration-structure builds.
            if buffers.packing.unwrap_or_default() == MaterialPacking::default()
                && !buffers.mesh.usage().contains(Usage::BLAS_INPUT)
                && let Some(writes) = authored_mesh_writes(buffers.layout, previous, mesh)
            {
                let bytes = writes.iter().map(|(_, data)| data.len()).sum();
                if let Err(error) = gpu_errors(device, "updating indexed visibility mesh", || {
                    for (offset, data) in writes {
                        queue.write_buffer(&buffers.mesh, offset as u64, data);
                    }
                }) {
                    self.mesh = None;
                    return Err(error);
                }
                buffers.shadow = depth::ShadowVertices::Original;
                *previous = mesh.clone();
                buffers.packing = compact.then_some(MaterialPacking::default());
                self.mesh_upload_bytes = bytes;
                return Ok(());
            }
        }
        if !self.ray_shadows
            && let Some((previous, buffers)) = &self.mesh
            && buffers.packing.unwrap_or_default() == MaterialPacking::default()
            && let Some(resize) = MeshResize::new(buffers, previous, mesh)
        {
            let bytes = resize.upload_bytes();
            let copied = resize.copy_bytes();
            let mut replacement = gpu_errors(device, "resizing indexed visibility mesh", || {
                resize.upload(device, queue, buffers)
            })??;
            replacement.packing = compact.then_some(MaterialPacking::default());
            self.mesh = Some((mesh.clone(), replacement));
            self.mesh_upload_bytes = bytes;
            self.mesh_copy_bytes = copied;
            return Ok(());
        }
        let vertices = if let Some(len) = mesh.material_vertex_count() {
            let mut chunks = Vec::new();
            mesh.visit_material_vertex_chunks(0..len, |_, chunk| chunks.push(chunk))
                .expect("full material vertex range");
            let packing = compact.then(|| {
                if edited {
                    MaterialPacking::default()
                } else {
                    MaterialPacking::select(&chunks)
                }
            });
            VertexUpload::Material { chunks, packing }
        } else {
            VertexUpload::Plain(bytemuck::cast_slice(mesh.vertices()))
        };
        let format = if mesh.wide_indices().is_some() {
            wgpu::IndexFormat::Uint32
        } else {
            wgpu::IndexFormat::Uint16
        };
        let mut buffers = gpu_errors(device, "uploading indexed visibility mesh", || {
            MeshBuffers::new(
                device,
                queue,
                vertices,
                mesh.index_bytes(),
                format,
                self.ray_shadows,
            )
        })??;
        if !edited {
            buffers.shadow = depth::ShadowVertices::Pending;
        }
        if let Some(packing) = buffers.packing
            && std::env::var_os("ZEPH_COMPACT_VERTICES").is_some()
        {
            let count = mesh.material_vertex_count().unwrap();
            eprintln!(
                "indexed_material_vertices count={count} stride={} bytes={} original_bytes={} {packing:?}",
                packing.layout().stride,
                buffers.layout.vertex_bytes(),
                count * MATERIAL_VERTEX_BYTES,
            );
        }
        self.mesh_upload_bytes = buffers.layout.allocation_bytes();
        self.mesh = Some((mesh.clone(), buffers));
        Ok(())
    }
}

fn authored_mesh_writes<'a>(
    layout: MeshUploadLayout,
    previous: &VisibilityMesh,
    mesh: &'a VisibilityMesh,
) -> Option<Vec<(usize, &'a [u8])>> {
    let mut retained = mesh
        .authored_vertex_copies(previous)?
        .iter()
        .filter(|copy| copy.source.start == copy.destination)
        .map(|copy| copy.source.clone())
        .peekable();
    retained.peek()?;
    let vertex_count = mesh.material_vertex_count()?;
    let vertex_bytes = vertex_count * MATERIAL_VERTEX_BYTES;
    let indices: &[u8] = bytemuck::cast_slice(mesh.wide_indices()?);
    let prior_indices: &[u8] = bytemuck::cast_slice(previous.wide_indices()?);
    if layout.vertex_bytes() != vertex_bytes
        || layout.index_bytes() != indices.len()
        || prior_indices.len() != indices.len()
    {
        return None;
    }
    let mut writes = vertex_gap_writes(mesh, vertex_count, retained)?;
    if std::ptr::eq(indices, prior_indices) {
        return Some(writes);
    }

    let mut dirty_start = None;
    for (chunk, (before, after)) in prior_indices
        .chunks(INDEX_COMPARE_BYTES)
        .zip(indices.chunks(INDEX_COMPARE_BYTES))
        .enumerate()
    {
        let offset = chunk * INDEX_COMPARE_BYTES;
        if before != after {
            dirty_start.get_or_insert(offset);
        } else if let Some(start) = dirty_start.take() {
            writes.push((vertex_bytes + start, &indices[start..offset]));
            if writes.len() > MAX_PATCH_WRITES {
                return None;
            }
        }
    }
    if let Some(start) = dirty_start {
        writes.push((vertex_bytes + start, &indices[start..]));
    }
    (writes.len() <= MAX_PATCH_WRITES).then_some(writes)
}

fn vertex_gap_writes(
    mesh: &VisibilityMesh,
    vertex_count: usize,
    covered: impl IntoIterator<Item = Range<usize>>,
) -> Option<Vec<(usize, &[u8])>> {
    let mut writes = Vec::new();
    let mut add_vertices = |range| {
        mesh.visit_material_vertex_chunks(range, |start, chunk| {
            writes.push((start * MATERIAL_VERTEX_BYTES, bytemuck::cast_slice(chunk)));
        })
    };
    let mut offset = 0;
    for range in covered {
        add_vertices(offset..range.start)?;
        offset = range.end;
    }
    add_vertices(offset..vertex_count)?;
    (writes.len() <= MAX_PATCH_WRITES).then_some(writes)
}
