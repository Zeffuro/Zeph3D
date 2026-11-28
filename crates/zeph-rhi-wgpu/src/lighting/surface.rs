use anyhow::Result;
use zeph_rhi::Extent;

use super::{
    DEPTH_FORMAT, HDR_FORMAT, SAMPLED_ATTACHMENT, VERTEX_BUFFERS, attachment, bind_group,
    bind_layout, pipeline, texture_binding,
};
use crate::gpu_errors;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AoShade {
    Off,
    Positions,
    OpaqueDepth,
}

impl AoShade {
    pub(super) fn index(self) -> usize {
        self as usize
    }

    pub(super) fn enabled(self) -> bool {
        self != Self::Off
    }
}

pub(super) struct Surface {
    pub(super) position: wgpu::TextureView,
    depth: Option<wgpu::TextureView>,
    pub(super) group: wgpu::BindGroup,
    pub(super) fill: wgpu::RenderPipeline,
    pub(super) shade: wgpu::RenderPipeline,
    pub(super) layout: wgpu::BindGroupLayout,
    opaque_shade: Option<OpaqueShade>,
    opaque_group: Option<wgpu::BindGroup>,
    extent: Extent,
    sampled_depth: bool,
}

struct OpaqueShade {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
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
            depth: Some(depth),
            group,
            fill,
            shade,
            layout,
            opaque_shade: None,
            opaque_group: None,
            extent,
            sampled_depth,
        }
    }

    pub(super) fn prepare_opaque_shade(
        &mut self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        scene: &wgpu::BindGroupLayout,
        shade: &wgpu::BindGroupLayout,
    ) -> Result<()> {
        if self.opaque_shade.is_none() {
            self.opaque_shade = Some(gpu_errors(
                device,
                "creating opaque AO depth shade",
                || {
                    let layout = bind_layout(
                        device,
                        "Opaque AO depth layout",
                        &[
                            texture_binding(
                                0,
                                wgpu::TextureSampleType::Float { filterable: false },
                                wgpu::TextureViewDimension::D2,
                            ),
                            texture_binding(
                                1,
                                wgpu::TextureSampleType::Depth,
                                wgpu::TextureViewDimension::D2,
                            ),
                        ],
                    );
                    let pipeline = pipeline(
                        device,
                        shader,
                        &[Some(scene), Some(shade), Some(&layout)],
                        ("vs_lit", &VERTEX_BUFFERS),
                        Some(("fs_lit_ao_depth", HDR_FORMAT)),
                        true,
                        1,
                    );
                    OpaqueShade { layout, pipeline }
                },
            )?);
        }
        Ok(())
    }

    pub(super) fn prepare_targets(
        &mut self,
        device: &wgpu::Device,
        extent: Extent,
        sampled_depth: bool,
        opaque: bool,
    ) -> Result<()> {
        if self.extent != extent {
            let (position, depth, group) = gpu_errors(device, "resizing wgpu AO targets", || {
                targets(device, extent, &self.layout, sampled_depth)
            })?;
            (self.position, self.depth, self.group) = (position, Some(depth), group);
            self.extent = extent;
            self.sampled_depth = sampled_depth;
            self.opaque_group = None;
        } else if self.depth.is_none() || self.sampled_depth != sampled_depth {
            self.depth = Some(gpu_errors(device, "preparing wgpu AO depth", || {
                depth_target(device, extent, sampled_depth)
            })?);
            self.sampled_depth = sampled_depth;
            self.opaque_group = None;
        }
        if !opaque {
            self.opaque_group = None;
        } else if self.opaque_group.is_none() {
            self.opaque_group = Some(gpu_errors(device, "binding opaque AO depth", || {
                bind_group(
                    device,
                    "Opaque AO depth textures",
                    &self.opaque_shader().layout,
                    &[
                        wgpu::BindingResource::TextureView(&self.position),
                        wgpu::BindingResource::TextureView(self.depth()),
                    ],
                )
            })?);
        }
        Ok(())
    }

    pub(super) fn release_opaque_depth(&mut self, retain_depth_for_rays: bool) {
        if self.opaque_group.take().is_some() && !retain_depth_for_rays {
            self.depth = None;
        }
    }

    pub(super) fn depth(&self) -> &wgpu::TextureView {
        self.depth.as_ref().expect("prepared AO depth target")
    }

    pub(super) fn shade_mode(&self) -> AoShade {
        if self.opaque_group.is_some() {
            AoShade::OpaqueDepth
        } else {
            AoShade::Positions
        }
    }

    pub(super) fn shade_layout(&self, ao: AoShade) -> &wgpu::BindGroupLayout {
        if ao == AoShade::OpaqueDepth {
            &self.opaque_shader().layout
        } else {
            &self.layout
        }
    }

    pub(super) fn shade_pipeline(&self, ao: AoShade) -> &wgpu::RenderPipeline {
        if ao == AoShade::OpaqueDepth {
            &self.opaque_shader().pipeline
        } else {
            &self.shade
        }
    }

    pub(super) fn shade_group(&self, ao: AoShade) -> &wgpu::BindGroup {
        if ao == AoShade::OpaqueDepth {
            self.opaque_group
                .as_ref()
                .expect("prepared opaque AO depth group")
        } else {
            &self.group
        }
    }

    fn opaque_shader(&self) -> &OpaqueShade {
        self.opaque_shade
            .as_ref()
            .expect("prepared opaque AO depth pipeline")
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
    let depth = depth_target(device, extent, sampled_depth);
    let group = bind_group(
        device,
        "Lighting surface texture",
        layout,
        &[wgpu::BindingResource::TextureView(&position)],
    );
    (position, depth, group)
}

fn depth_target(device: &wgpu::Device, extent: Extent, sampled: bool) -> wgpu::TextureView {
    attachment(
        device,
        "Lighting surface depth",
        extent,
        DEPTH_FORMAT,
        1,
        if sampled {
            SAMPLED_ATTACHMENT
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        },
    )
}
