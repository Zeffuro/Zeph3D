use std::rc::Rc;

use anyhow::Result;
use ash::vk;
use zeph_rhi::{AntiAliasing, LightingVertex};

use crate::{
    context::Gpu,
    multisample::HDR_FORMAT,
    pipeline::{Blend, Graphics, Pipeline},
};

use super::{Bindings, radiance_3d::VERTEX_STRIDE};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum GeometryPass {
    Shadow,
    ShadowFar,
    LocalShadow,
    Shade,
    Surface,
    ShadeAo,
}

impl GeometryPass {
    pub(super) fn shade(ao: bool) -> Self {
        if ao { Self::ShadeAo } else { Self::Shade }
    }

    pub(super) fn is_shadow(self) -> bool {
        matches!(self, Self::Shadow | Self::ShadowFar | Self::LocalShadow)
    }

    pub(super) fn is_shade(self) -> bool {
        matches!(self, Self::Shade | Self::ShadeAo)
    }
}

pub(super) fn geometry_pipeline(
    gpu: Rc<Gpu>,
    bindings: &Bindings,
    pass: GeometryPass,
    anti_aliasing: AntiAliasing,
) -> Result<Pipeline> {
    flat_pipeline(gpu, bindings, pass, anti_aliasing, false, None)
}

pub(super) fn radiance_pipeline(
    gpu: Rc<Gpu>,
    bindings: &Bindings,
    anti_aliasing: AntiAliasing,
    ao: bool,
) -> Result<Pipeline> {
    flat_pipeline(
        gpu,
        bindings,
        GeometryPass::shade(ao),
        anti_aliasing,
        true,
        None,
    )
}

pub(super) fn terrain_pipeline(
    gpu: Rc<Gpu>,
    bindings: &Bindings,
    anti_aliasing: AntiAliasing,
    ao: bool,
    radiance: bool,
    layout: vk::DescriptorSetLayout,
) -> Result<Pipeline> {
    flat_pipeline(
        gpu,
        bindings,
        GeometryPass::shade(ao),
        anti_aliasing,
        radiance,
        Some(layout),
    )
}

fn flat_pipeline(
    gpu: Rc<Gpu>,
    bindings: &Bindings,
    pass: GeometryPass,
    anti_aliasing: AntiAliasing,
    radiance: bool,
    terrain: Option<vk::DescriptorSetLayout>,
) -> Result<Pipeline> {
    let vertex = [
        vk::VertexInputBindingDescription::default()
            .stride(size_of::<LightingVertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX),
        vk::VertexInputBindingDescription::default()
            .binding(1)
            .stride(VERTEX_STRIDE)
            .input_rate(vk::VertexInputRate::VERTEX),
    ];
    let attr = |location, format, offset| {
        vk::VertexInputAttributeDescription::default()
            .location(location)
            .format(format)
            .offset(offset as u32)
    };
    let attributes = [
        attr(
            0,
            vk::Format::R32G32B32_SFLOAT,
            std::mem::offset_of!(LightingVertex, position),
        ),
        attr(
            1,
            vk::Format::R32G32B32_SFLOAT,
            std::mem::offset_of!(LightingVertex, normal),
        ),
        attr(
            2,
            vk::Format::R32G32B32A32_SFLOAT,
            std::mem::offset_of!(LightingVertex, albedo_metallic),
        ),
        attr(
            3,
            vk::Format::R32_SFLOAT,
            std::mem::offset_of!(LightingVertex, roughness),
        ),
        attr(
            4,
            vk::Format::R32_SFLOAT,
            std::mem::offset_of!(LightingVertex, emission),
        ),
        attr(5, vk::Format::R32G32B32_SFLOAT, 0).binding(1),
    ];
    let layouts = [
        bindings.uniform_layout,
        bindings.shade_layout,
        bindings.sampled_layout,
        terrain.unwrap_or_default(),
    ];
    let lit_attribute_count = attributes.len() - 1 + usize::from(radiance);
    let (vertex_name, mut fragment, color, mut layout_count, attribute_count) = match pass {
        GeometryPass::Shadow => (c"vs_shadow", None, None, 1, 1),
        GeometryPass::ShadowFar => (c"vs_shadow_far", None, None, 1, 1),
        GeometryPass::LocalShadow => (c"vs_local_shadow", None, None, 1, 1),
        GeometryPass::Shade => (
            c"vs_lit",
            Some(c"fs_lit"),
            Some(HDR_FORMAT),
            2,
            lit_attribute_count,
        ),
        GeometryPass::Surface => (
            c"vs_lit",
            Some(c"fs_surface"),
            Some(HDR_FORMAT),
            1,
            lit_attribute_count,
        ),
        GeometryPass::ShadeAo => (
            c"vs_lit",
            Some(c"fs_lit_ao"),
            Some(HDR_FORMAT),
            3,
            lit_attribute_count,
        ),
    };
    let shader: &[u8] = if terrain.is_some() {
        fragment = Some(match pass {
            GeometryPass::Shade => c"fs_terrain",
            GeometryPass::ShadeAo => c"fs_terrain_ao",
            _ => unreachable!("terrain pipelines shade flat geometry"),
        });
        layout_count = layouts.len();
        include_bytes!(concat!(env!("OUT_DIR"), "/hdr_terrain.spv"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/lighting.spv"))
    };
    Pipeline::new(
        gpu,
        &layouts[..layout_count],
        Graphics {
            shader,
            vertex: if radiance {
                c"vs_lit_radiance"
            } else {
                vertex_name
            },
            fragment,
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&vertex[..1 + usize::from(radiance)])
                .vertex_attribute_descriptions(&attributes[..attribute_count]),
            colors: color.as_slice(),
            depth: true,
            blend: Blend::Replace,
            anti_aliasing,
        },
    )
}
