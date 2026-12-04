use anyhow::Result;
use glam::Mat4;
use zeph_rhi::{Draw, Frame, MotionVertex};

use super::RenderDevice;
use crate::lighting::IndexedMotionPrepare;

impl RenderDevice {
    pub(crate) fn indexed_hdr_motion_supported(
        &self,
        frame: Frame<'_>,
        explicit_flat: bool,
        has_prior_basis: bool,
    ) -> bool {
        let Some(lighting) = frame.lighting else {
            return false;
        };
        let limits = self.device.limits();
        let indirect = self.uses_visibility_compute(frame);
        let basis = frame
            .visibility
            .and_then(|batch| batch.resident_instances())
            .is_some_and(|resident| !resident.bases().is_empty());
        self.indexed_pose_motion_supported(frame, explicit_flat || has_prior_basis)
            && limits.max_bindings_per_bind_group >= 10
            && limits.max_bind_groups >= 4
            && limits.max_uniform_buffers_per_shader_stage >= 3
            && limits.max_sampled_textures_per_shader_stage >= 9 + u32::from(lighting.uses_ao())
            && limits.max_samplers_per_shader_stage >= 6
            && limits.max_inter_stage_shader_variables >= 14
            && limits.max_vertex_attributes
                >= if basis {
                    14
                } else if indirect {
                    9
                } else {
                    11
                }
            && limits.max_vertex_buffers
                >= if basis {
                    3
                } else if indirect && !explicit_flat {
                    1
                } else {
                    2
                }
    }

    pub(crate) fn prepare_temporal_indexed_hdr_motion(
        &mut self,
        frame: Frame<'_>,
        settings: &wgpu::Buffer,
        depths: [&wgpu::TextureView; 2],
        explicit_flat: bool,
        visualize_motion: bool,
        prior_bases: usize,
    ) -> Result<()> {
        let camera = self
            .visibility
            .indexed_camera(frame, self.uses_visibility_compute(frame));
        let layout = self.textures.lighting_material_layout(&self.device)?;
        let scene = frame.lighting.expect("prepared temporal HDR frame");
        let cache = self.radiance_3d.get_mut().as_ref();
        let radiance = scene
            .radiance_3d
            .filter(|_| !visualize_motion && frame.uses_3d_radiance())
            .and_then(|plan| cache?.indexed_output(plan));
        let lighting = self.lighting[0]
            .as_mut()
            .expect("prepared temporal HDR lighting");
        if scene.shows_sky() {
            lighting.prepare_sky(&self.device, 1, true)?;
        }
        lighting.prepare_indexed_motion(
            &self.device,
            layout,
            IndexedMotionPrepare {
                camera,
                radiance,
                settings,
                depths,
                candidates: frame.visibility.unwrap().instance_count() + 3 * prior_bases,
                ao: scene.uses_ao(),
                has_solid: frame.draws.iter().copied().any(Draw::is_solid_hdr_material),
                has_flat: !scene.vertices.is_empty(),
                explicit_flat,
                terrain: frame
                    .terrain
                    .map(|_| &self.terrain.as_ref().unwrap().layout),
            },
        )
    }

    pub(crate) fn write_temporal_indexed_hdr_motion(&self, clip: Mat4, poses: &[[f32; 4]]) {
        self.lighting[0]
            .as_ref()
            .expect("prepared temporal HDR lighting")
            .write_indexed_motion(&self.queue, clip.to_cols_array_2d(), poses);
    }

    pub(crate) fn write_temporal_mixed_hdr_motion(&self, vertices: &[MotionVertex]) {
        self.lighting[0]
            .as_ref()
            .expect("prepared temporal HDR lighting")
            .write_mixed_motion(&self.queue, vertices);
    }
}
