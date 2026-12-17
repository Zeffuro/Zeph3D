use anyhow::{Context, Result};
use zeph_rhi::{VisibilityFrame, VisibilityMaterialVertex, VisibilityMesh};

use super::{MeshBuffers, Usage, Visibility, buffer};

const STRIDE: usize = size_of::<[f32; 8]>();
const AUTO_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub(super) enum ShadowVertices {
    #[default]
    Pending,
    Original,
    Compact(wgpu::Buffer),
}

fn selected(request: Option<&str>, count: usize, discrete: bool, backend: wgpu::Backend) -> bool {
    match request {
        Some("0") => false,
        Some("1") => true,
        _ => {
            discrete
                && matches!(backend, wgpu::Backend::Dx12 | wgpu::Backend::Vulkan)
                && (65_536..=AUTO_MAX_BYTES / STRIDE).contains(&count)
        }
    }
}

fn encode(v: &VisibilityMaterialVertex) -> [f32; 8] {
    [
        v.position[0],
        v.position[1],
        v.position[2],
        v.color[3],
        v.uv[0],
        v.uv[1],
        v.surface[2],
        v.surface[3],
    ]
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &VisibilityMesh,
    count: usize,
    size: wgpu::BufferSize,
) -> Result<Option<wgpu::Buffer>> {
    let dst = match crate::scoped_gpu_result(device, || {
        buffer(
            device,
            "Shadow vertices",
            size.get(),
            Usage::COPY_DST | Usage::VERTEX,
        )
    }) {
        Ok(dst) => dst,
        Err(wgpu::Error::OutOfMemory { .. }) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let written = crate::scoped_gpu_result(device, || {
        let mut staging = queue.write_buffer_with(&dst, 0, size)?;
        let mut scratch = Vec::with_capacity(4096);
        mesh.visit_material_vertex_chunks(0..count, |start, chunk| {
            let mut offset = start * STRIDE;
            for block in chunk.chunks(4096) {
                scratch.clear();
                scratch.extend(block.iter().map(encode));
                let end = offset + block.len() * STRIDE;
                staging
                    .slice(offset..end)
                    .copy_from_slice(bytemuck::cast_slice(&scratch));
                offset = end;
            }
        })
    });
    match written {
        Ok(Some(())) => Ok(Some(dst)),
        Ok(None) | Err(wgpu::Error::OutOfMemory { .. }) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Visibility {
    pub(in crate::visibility) fn prepare_shadow_vertices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        deforming: bool,
        request: impl FnOnce() -> Option<String>,
    ) -> Result<()> {
        if self.ray_shadows {
            return Ok(());
        }
        let Some((mesh, buffers)) = &mut self.mesh else {
            return Ok(());
        };
        if deforming {
            buffers.shadow = ShadowVertices::Original;
        }
        if !matches!(buffers.shadow, ShadowVertices::Pending) {
            return Ok(());
        }
        buffers.shadow = ShadowVertices::Original;
        let Some(count) = mesh.material_vertex_count() else {
            return Ok(());
        };
        if mesh.wide_indices().is_none() {
            return Ok(());
        }
        let request = request();
        let info = device.adapter_info();
        if !selected(
            request.as_deref(),
            count,
            info.device_type == wgpu::DeviceType::DiscreteGpu,
            info.backend,
        ) {
            return Ok(());
        }
        let Some(bytes) = count.checked_mul(STRIDE) else {
            return Ok(());
        };
        let Some(size) = wgpu::BufferSize::new(bytes as u64) else {
            return Ok(());
        };
        if size.get() > device.limits().max_buffer_size {
            return Ok(());
        }
        if let Some(vertices) =
            upload(device, queue, mesh, count, size).context("upload shadow vertices")?
        {
            buffers.shadow = ShadowVertices::Compact(vertices);
            self.mesh_upload_bytes += bytes;
            if request.is_some() {
                eprintln!("shadow_vertices count={count} stride={STRIDE} bytes={bytes}");
            }
        }
        Ok(())
    }

    pub(crate) fn compact_shadows(&self, batch: VisibilityFrame<'_>) -> bool {
        matches!(self.geometry(batch).shadow, ShadowVertices::Compact(_))
    }
}

impl MeshBuffers {
    pub(in crate::visibility) fn bind_shadow(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let ShadowVertices::Compact(vertices) = &self.shadow {
            pass.set_vertex_buffer(0, vertices.slice(..));
            self.bind_indices(pass);
        } else {
            self.bind(pass);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::Backend;

    #[test]
    fn compact_shadow_policy_respects_device_size_and_override() {
        for api in [Backend::Vulkan, Backend::Dx12] {
            assert!(selected(None, 65_536, true, api));
            assert!(!selected(None, 65_535, true, api));
            assert!(!selected(None, 65_536, false, api));
            assert!(selected(None, AUTO_MAX_BYTES / STRIDE, true, api));
            assert!(!selected(None, AUTO_MAX_BYTES / STRIDE + 1, true, api));
            assert!(!selected(Some("0"), 80_000, true, api));
            assert!(selected(Some("1"), 3, false, api));
        }
        assert!(!selected(None, 80_000, true, Backend::Metal));
    }

    #[test]
    fn shadow_input_keeps_cutout_and_sidedness_bits() {
        let v = VisibilityMaterialVertex {
            position: [-0., 0.125, -17.],
            color: [0.1, 0.2, 0.3, 0.47],
            uv: [4.1, -3.2],
            surface: [0.34, 1.0, 0.45, 2.0],
            ..Default::default()
        };
        let expected = [-0., 0.125, -17., 0.47, 4.1, -3.2, 0.45, 2.0];
        assert_eq!(encode(&v).map(f32::to_bits), expected.map(f32::to_bits));
    }
}
