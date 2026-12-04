use anyhow::Result;

use super::{Inputs, decal_history, fullscreen, gpu_errors, pipeline, target};

#[cfg(test)]
mod tests;

pub(super) struct DecalResponse {
    pipeline: wgpu::RenderPipeline,
    groups: [wgpu::BindGroup; 2],
    output: wgpu::TextureView,
}

impl DecalResponse {
    pub fn new(
        device: &wgpu::Device,
        input: &Inputs<'_>,
        history: &decal_history::DecalHistory,
    ) -> Result<Self> {
        gpu_errors(device, "preparing HDR decal response", || {
            let format = wgpu::TextureFormat::R8Unorm;
            let pipeline = pipeline(
                device,
                &decal_history::shader(device),
                ("HDR decal response", None),
                ("vs_fullscreen", "fs_decal_response"),
                &[],
                &[target(format)],
                None,
            );
            let size = input.depth[0].texture().size();
            let mut usage =
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            if cfg!(test) {
                usage |= wgpu::TextureUsages::COPY_SRC;
            }
            let output = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("HDR decal response mask"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default());
            Self {
                groups: std::array::from_fn(|write| {
                    history.bind_response(device, &pipeline, input, write)
                }),
                pipeline,
                output,
            }
        })
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, write: usize) -> &wgpu::Texture {
        fullscreen(
            encoder,
            "HDR decal response",
            (&self.pipeline, &self.groups[write]),
            &self.output,
            None,
        );
        self.output.texture()
    }
}
