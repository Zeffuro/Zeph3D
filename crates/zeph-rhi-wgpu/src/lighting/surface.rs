use anyhow::Result;
use zeph_rhi::Extent;

use super::screen_ao::ScreenAo;
use super::{
    DEPTH_FORMAT, HDR_FORMAT, SAMPLED_ATTACHMENT, VERTEX_BUFFERS, attachment, bind_group,
    bind_layout, pipeline, texture_binding,
};
use crate::gpu_errors;

pub(super) fn sample_pattern(source: &'static str) -> std::borrow::Cow<'static, str> {
    let shift = match std::env::var("ZEPH_AO_TILE").as_deref() {
        Ok("2") => 1,
        Ok("4") => 2,
        Ok("8") => 3,
        _ => return source.into(),
    };
    // Nearby lanes can fetch the same ring from adjacent texels without reducing sample count.
    let pattern = "var pattern = u32(pixel.x) ^ (u32(pixel.y) * 0x9e3779b9u);";
    assert!(source.contains(pattern));
    let tile = format!("let tile = vec2u(pixel) >> vec2u({shift}u);");
    let hash = "var pattern = tile.x ^ (tile.y * 0x9e3779b9u);";
    source.replace(pattern, &format!("{tile} {hash}")).into()
}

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
    pub(super) screen: Option<ScreenAo>,
    pub(super) position: wgpu::TextureView,
    depth: Option<wgpu::TextureView>,
    pub(super) group: wgpu::BindGroup,
    pub(super) fill: wgpu::RenderPipeline,
    pub(super) layout: wgpu::BindGroupLayout,
    opaque_layout: Option<wgpu::BindGroupLayout>,
    opaque_group: Option<wgpu::BindGroup>,
    extent: Extent,
    sampled_depth: bool,
}

impl Surface {
    pub(super) fn new(
        device: &wgpu::Device,
        extent: Extent,
        (shader, uniforms): (&wgpu::ShaderModule, &wgpu::Buffer),
        scene_layout: &wgpu::BindGroupLayout,
        (sampled_depth, compact, screen_scale): (bool, bool, Option<u32>),
    ) -> Self {
        let (position, depth) = targets(device, extent, sampled_depth, compact);
        let screen =
            screen_scale.map(|scale| ScreenAo::new(device, uniforms, &position, extent, scale));
        let layout = surface_layout(device, screen.is_some(), false);
        let group = surface_group(device, &layout, &position, screen.as_ref(), None);
        let fill = pipeline(
            device,
            shader,
            &[Some(scene_layout)],
            ("vs_lit", &VERTEX_BUFFERS),
            Some(("fs_surface", HDR_FORMAT)),
            true,
            1,
        );
        Self {
            screen,
            position,
            depth: Some(depth),
            group,
            fill,
            layout,
            opaque_layout: None,
            opaque_group: None,
            extent,
            sampled_depth,
        }
    }

    pub(super) fn prepare_targets(
        &mut self,
        device: &wgpu::Device,
        extent: Extent,
        sampled_depth: bool,
        opaque: bool,
        compact: bool,
    ) -> Result<()> {
        if self.extent != extent || self.position.texture().format() != position_format(compact) {
            let (position, depth, group, screen) =
                gpu_errors(device, "resizing wgpu AO targets", || {
                    let (position, depth) = targets(device, extent, sampled_depth, compact);
                    let screen = self
                        .screen
                        .as_ref()
                        .map(|s| s.resized(device, &position, extent));
                    let group =
                        surface_group(device, &self.layout, &position, screen.as_ref(), None);
                    (position, depth, group, screen)
                })?;
            (self.position, self.depth, self.group) = (position, Some(depth), group);
            self.screen = screen;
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
            if self.opaque_layout.is_none() {
                self.opaque_layout = Some(gpu_errors(
                    device,
                    "creating opaque AO depth layout",
                    || surface_layout(device, self.screen.is_some(), true),
                )?);
            }
            self.opaque_group = Some(gpu_errors(device, "binding opaque AO depth", || {
                surface_group(
                    device,
                    self.shade_layout(AoShade::OpaqueDepth),
                    &self.position,
                    self.screen.as_ref(),
                    Some(self.depth()),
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
            self.opaque_layout
                .as_ref()
                .expect("prepared opaque AO depth layout")
        } else {
            &self.layout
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
}

pub(super) fn position_format(compact: bool) -> wgpu::TextureFormat {
    if compact {
        wgpu::TextureFormat::R32Float
    } else {
        HDR_FORMAT
    }
}

fn targets(
    device: &wgpu::Device,
    extent: Extent,
    sampled_depth: bool,
    compact: bool,
) -> (wgpu::TextureView, wgpu::TextureView) {
    let position = attachment(
        device,
        "Lighting surface position",
        extent,
        position_format(compact),
        1,
        SAMPLED_ATTACHMENT,
    );
    let depth = depth_target(device, extent, sampled_depth);
    (position, depth)
}

fn surface_layout(device: &wgpu::Device, screen: bool, depth: bool) -> wgpu::BindGroupLayout {
    let mut entries = Vec::with_capacity(3);
    for binding in 0..=u32::from(screen) {
        entries.push(texture_binding(
            binding,
            wgpu::TextureSampleType::Float { filterable: false },
            wgpu::TextureViewDimension::D2,
        ));
    }
    if depth {
        entries.push(texture_binding(
            entries.len() as u32,
            wgpu::TextureSampleType::Depth,
            wgpu::TextureViewDimension::D2,
        ));
    }
    bind_layout(device, "Lighting surface layout", &entries)
}

fn surface_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    position: &wgpu::TextureView,
    screen: Option<&ScreenAo>,
    depth: Option<&wgpu::TextureView>,
) -> wgpu::BindGroup {
    let mut views = vec![wgpu::BindingResource::TextureView(position)];
    if let Some(screen) = screen {
        views.push(wgpu::BindingResource::TextureView(&screen.resolved));
    }
    if let Some(depth) = depth {
        views.push(wgpu::BindingResource::TextureView(depth));
    }
    bind_group(device, "Lighting surface textures", layout, &views)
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
