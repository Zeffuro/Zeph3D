use anyhow::Result;
use zeph_rhi::Extent;

use super::{
    DEPTH_FORMAT, HDR_FORMAT, SAMPLED_ATTACHMENT, VERTEX_BUFFERS, attachment, bind_group,
    bind_layout, pipeline, texture_binding,
};
use crate::gpu_errors;

pub(super) struct Surface {
    pub(super) position: wgpu::TextureView,
    pub(super) depth: wgpu::TextureView,
    pub(super) group: wgpu::BindGroup,
    pub(super) fill: wgpu::RenderPipeline,
    pub(super) shade: wgpu::RenderPipeline,
    pub(super) layout: wgpu::BindGroupLayout,
    extent: Extent,
    sampled_depth: bool,
}

impl Surface {
    pub(super) fn new(
        device: &wgpu::Device,
        extent: Extent,
        samples: u32,
        shader: &wgpu::ShaderModule,
        scene_layout: &wgpu::BindGroupLayout,
        shade_layout: &wgpu::BindGroupLayout,
        sampled_depth: bool,
    ) -> Self {
        let layout = bind_layout(
            device,
            "Lighting surface layout",
            &[texture_binding(
                0,
                wgpu::TextureSampleType::Float { filterable: false },
                wgpu::TextureViewDimension::D2,
            )],
        );
        let fill = pipeline(
            device,
            shader,
            &[Some(scene_layout)],
            ("vs_lit", &VERTEX_BUFFERS),
            Some(("fs_surface", HDR_FORMAT)),
            true,
            1,
        );
        let shade = pipeline(
            device,
            shader,
            &[Some(scene_layout), Some(shade_layout), Some(&layout)],
            ("vs_lit", &VERTEX_BUFFERS),
            Some(("fs_lit_ao", HDR_FORMAT)),
            true,
            samples,
        );
        let (position, depth, group) = targets(device, extent, &layout, sampled_depth);
        Self {
            position,
            depth,
            group,
            fill,
            shade,
            layout,
            extent,
            sampled_depth,
        }
    }

    pub(super) fn resize(&mut self, device: &wgpu::Device, extent: Extent) -> Result<()> {
        if self.extent != extent {
            (self.position, self.depth, self.group) =
                gpu_errors(device, "resizing wgpu AO targets", || {
                    targets(device, extent, &self.layout, self.sampled_depth)
                })?;
            self.extent = extent;
        }
        Ok(())
    }
}

fn targets(
    device: &wgpu::Device,
    extent: Extent,
    layout: &wgpu::BindGroupLayout,
    sampled_depth: bool,
) -> (wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup) {
    let position = attachment(
        device,
        "Lighting surface position",
        extent,
        HDR_FORMAT,
        1,
        SAMPLED_ATTACHMENT,
    );
    let depth = attachment(
        device,
        "Lighting surface depth",
        extent,
        DEPTH_FORMAT,
        1,
        if sampled_depth {
            SAMPLED_ATTACHMENT
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        },
    );
    let group = bind_group(
        device,
        "Lighting surface texture",
        layout,
        &[wgpu::BindingResource::TextureView(&position)],
    );
    (position, depth, group)
}
