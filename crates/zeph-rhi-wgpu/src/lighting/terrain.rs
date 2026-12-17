use anyhow::Result;
use zeph_rhi::HDR_TERRAIN_SURFACE_SHADER;

use super::{
    AoShade, HDR_FORMAT, Lighting, Surface, VERTEX_BUFFERS, pipeline, radiance::RADIANCE_BUFFERS,
};
use crate::gpu_errors;

impl Lighting {
    pub(crate) fn prepare_terrain_shade(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        samples: u32,
        uses_ao: bool,
        radiance: bool,
    ) -> Result<()> {
        let surface = uses_ao.then(|| self.surface.as_deref().expect("prepared AO resources"));
        let ao = surface.map_or(AoShade::Off, Surface::shade_mode);
        let slot = &mut self.terrain_shade[usize::from(radiance)][ao.index()];
        if slot.is_some() {
            return Ok(());
        }
        let fragment = match ao {
            AoShade::Off => "fs_terrain",
            AoShade::Positions => "fs_terrain_ao",
            AoShade::OpaqueDepth => "fs_terrain_ao_depth",
        };
        let vertex = if radiance {
            ("vs_lit_radiance", &RADIANCE_BUFFERS[..])
        } else {
            ("vs_lit", &VERTEX_BUFFERS[..])
        };
        *slot = Some(gpu_errors(device, "creating HDR terrain pipeline", || {
            let source = super::lighting_source(
                self.screen_scale,
                self.ray_shadows.is_some(),
                self.material_decals.is_some(),
            );
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("HDR terrain shader"),
                source: wgpu::ShaderSource::Wgsl(
                    format!("{source}\n{HDR_TERRAIN_SURFACE_SHADER}").into(),
                ),
            });
            pipeline(
                device,
                &shader,
                &[
                    Some(&self.scene_layout),
                    Some(&self.shade_layout),
                    surface.map(|surface| surface.shade_layout(ao)),
                    Some(layout),
                ],
                vertex,
                Some((fragment, HDR_FORMAT)),
                true,
                samples,
            )
        })?);
        Ok(())
    }
}
