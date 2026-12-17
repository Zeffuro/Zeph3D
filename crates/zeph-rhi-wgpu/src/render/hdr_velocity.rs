use anyhow::{Result, ensure};
use zeph_rhi::{Frame, HdrMotion};

use super::RenderDevice;
use crate::lighting::{DrawGeometry, opaque_material};

impl RenderDevice {
    pub(crate) fn hdr_velocity_supported(&self, frame: Frame<'_>) -> bool {
        let limits = self.device.limits();
        frame.lighting.is_some()
            && frame.visibility.is_none()
            && limits.max_bindings_per_bind_group >= 6
            && limits.max_uniform_buffers_per_shader_stage >= 2
            && (frame.draws.first().and_then(opaque_material).is_none()
                || (limits.max_bind_groups >= 4
                    && limits.max_bindings_per_bind_group >= 11
                    && limits.max_uniform_buffers_per_shader_stage >= 3
                    && limits.max_sampled_textures_per_shader_stage >= 6
                    && limits.max_vertex_buffers >= 3
                    && limits.max_vertex_attributes >= 9))
    }

    pub(crate) fn prepare_hdr_velocity(
        &mut self,
        frame: Frame<'_>,
        motion: HdrMotion<'_>,
        settings: &wgpu::Buffer,
        previous_depths: [&wgpu::TextureView; 2],
    ) -> Result<()> {
        ensure!(
            self.hdr_velocity_supported(frame),
            "unsupported HDR velocity frame"
        );
        ensure!(
            motion.flat.len() == frame.lighting.unwrap().vertices.len()
                && motion.materials.len() == frame.material_details.len(),
            "HDR velocity stream does not match the lighting frame"
        );
        let material_layout = frame
            .draws
            .first()
            .and_then(opaque_material)
            .map(|_| self.textures.lighting_material_layout(&self.device))
            .transpose()?;
        let lighting = frame.lighting.unwrap();
        let radiance = frame.uses_3d_radiance()
            && lighting
                .radiance_3d
                .is_some_and(|plan| plan.material_vertex_count() != 0);
        self.lighting[0]
            .as_mut()
            .expect("prepared temporal lighting")
            .prepare_velocity(
                &self.device,
                (material_layout, lighting.uses_ao(), radiance),
                motion,
                settings,
                previous_depths,
            )
    }

    pub(crate) fn write_hdr_velocity(&self, motion: HdrMotion<'_>) {
        self.lighting[0]
            .as_ref()
            .expect("prepared temporal lighting")
            .write_velocity(&self.queue, motion);
    }

    pub(crate) fn encode_hdr_velocity(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: Frame<'_>,
        current_depth: &wgpu::TextureView,
        output_motion: &wgpu::TextureView,
        previous: usize,
    ) {
        let geometry = DrawGeometry {
            vertices: &self.vertices,
            material_buffers: (!frame.material_details.is_empty())
                .then(|| [self.detail_buffer(), self.material_uv_buffer()]),
            textures: &self.textures,
        };
        self.lighting[0]
            .as_ref()
            .expect("prepared temporal lighting")
            .encode_velocity(
                encoder,
                frame,
                &geometry,
                (current_depth, output_motion),
                previous,
            );
    }
}
