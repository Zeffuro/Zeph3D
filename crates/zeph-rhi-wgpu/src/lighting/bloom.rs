use anyhow::Result;
use zeph_rhi::Extent;

use super::{
    HDR_FORMAT, SAMPLED_ATTACHMENT, attachment, bind_group, bind_layout, pipeline, texture_binding,
};
use crate::gpu_errors;

pub(super) struct Bloom {
    pub(super) view: wgpu::TextureView,
    pub(super) group: wgpu::BindGroup,
    pub(super) extract: wgpu::RenderPipeline,
    pub(super) resolve: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    extent: Extent,
}

impl Bloom {
    pub(super) fn new(
        device: &wgpu::Device,
        extent: Extent,
        color_format: wgpu::TextureFormat,
        shader: &wgpu::ShaderModule,
        scene_layout: &wgpu::BindGroupLayout,
        resolve_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let layout = bind_layout(
            device,
            "Lighting bloom layout",
            &[texture_binding(
                0,
                wgpu::TextureSampleType::Float { filterable: false },
                wgpu::TextureViewDimension::D2,
            )],
        );
        let extract = pipeline(
            device,
            shader,
            &[Some(scene_layout), Some(resolve_layout)],
            ("vs_resolve", &[]),
            Some(("fs_bloom", HDR_FORMAT)),
            false,
            1,
        );
        let resolve = pipeline(
            device,
            shader,
            &[Some(scene_layout), Some(resolve_layout), Some(&layout)],
            ("vs_resolve", &[]),
            Some(("fs_resolve_bloom", color_format)),
            false,
            1,
        );
        let (view, group) = target(device, extent, &layout);
        Self {
            view,
            group,
            extract,
            resolve,
            layout,
            extent,
        }
    }

    pub(super) fn resize(&mut self, device: &wgpu::Device, extent: Extent) -> Result<()> {
        if self.extent != extent {
            (self.view, self.group) = gpu_errors(device, "resizing wgpu bloom target", || {
                target(device, extent, &self.layout)
            })?;
            self.extent = extent;
        }
        Ok(())
    }
}

fn target(
    device: &wgpu::Device,
    extent: Extent,
    layout: &wgpu::BindGroupLayout,
) -> (wgpu::TextureView, wgpu::BindGroup) {
    let view = attachment(
        device,
        "Lighting bloom color",
        extent,
        HDR_FORMAT,
        1,
        SAMPLED_ATTACHMENT,
    );
    let group = bind_group(
        device,
        "Lighting bloom texture",
        layout,
        &[wgpu::BindingResource::TextureView(&view)],
    );
    (view, group)
}
