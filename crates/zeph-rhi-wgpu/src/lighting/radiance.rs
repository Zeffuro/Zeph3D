use anyhow::Result;

use super::{AoShade, HDR_FORMAT, LIT_VERTEX_LAYOUT, Lighting, Surface, pipeline};
use crate::{gpu_errors, render::radiance_3d::VERTEX_STRIDE};

pub(super) const RADIANCE_BUFFERS: [wgpu::VertexBufferLayout<'static>; 2] = [
    LIT_VERTEX_LAYOUT,
    wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![5 => Float32x3],
    },
];

impl Lighting {
    pub(crate) fn prepare_radiance_shade(
        &mut self,
        device: &wgpu::Device,
        uses_ao: bool,
        samples: u32,
    ) -> Result<()> {
        let surface = uses_ao.then(|| self.surface.as_ref().expect("prepared AO resources"));
        let ao = surface.map_or(AoShade::Off, Surface::shade_mode);
        if self.radiance_shade[ao.index()].is_none() {
            let fragment = match ao {
                AoShade::Off => "fs_lit",
                AoShade::Positions => "fs_lit_ao",
                AoShade::OpaqueDepth => "fs_lit_ao_depth",
            };
            self.radiance_shade[ao.index()] = Some(gpu_errors(
                device,
                "creating wgpu 3D radiance shade pipeline",
                || {
                    pipeline(
                        device,
                        &self.geometry,
                        &[
                            Some(&self.scene_layout),
                            Some(&self.shade_layout),
                            surface.map(|surface| surface.shade_layout(ao)),
                        ],
                        ("vs_lit_radiance", &RADIANCE_BUFFERS),
                        Some((fragment, HDR_FORMAT)),
                        true,
                        samples,
                    )
                },
            )?);
        }
        Ok(())
    }
}
