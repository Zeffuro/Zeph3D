use std::{cell::OnceCell, rc::Rc};

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::AntiAliasing;

use crate::{
    context::Gpu,
    multisample::HDR_FORMAT,
    pipeline::{Blend, Graphics, Pipeline},
};

use super::{Bindings, GeometryPass, Lighting, geometry_pipeline};

#[derive(Default)]
pub(super) struct SurfacePipelines {
    pub surface: Option<Pipeline>,
    pub shade_ao: Option<Pipeline>,
    pub screen_edges: Option<Pipeline>,
    pub screen_edges_supported: OnceCell<bool>,
}

impl Lighting {
    pub(crate) fn supports_screen_edges(&self) -> bool {
        *self
            .surface_pipelines
            .screen_edges_supported
            .get_or_init(|| self.gpu.supports_attachment_blend(HDR_FORMAT))
    }

    pub(super) fn prepare_surface_pipelines(&mut self, ao: bool, screen_edges: bool) -> Result<()> {
        let pipelines = &mut self.surface_pipelines;
        if (ao || screen_edges) && pipelines.surface.is_none() {
            pipelines.surface = Some(
                geometry_pipeline(
                    self.gpu.clone(),
                    &self.bindings,
                    GeometryPass::Surface,
                    AntiAliasing::Off,
                )
                .context("create Vulkan surface position pipeline")?,
            );
        }
        if ao && pipelines.shade_ao.is_none() {
            pipelines.shade_ao = Some(
                geometry_pipeline(
                    self.gpu.clone(),
                    &self.bindings,
                    GeometryPass::ShadeAo,
                    self.anti_aliasing,
                )
                .context("create Vulkan SSAO lighting pipeline")?,
            );
        }
        if screen_edges && pipelines.screen_edges.is_none() {
            pipelines.screen_edges = Some(
                screen_edges_pipeline(self.gpu.clone(), &self.bindings, self.anti_aliasing)
                    .context("create Vulkan Screen Edge pipeline")?,
            );
        }
        Ok(())
    }

    pub(super) fn record_screen_edges(&self, cmd: vk::CommandBuffer) {
        let pipeline = self
            .surface_pipelines
            .screen_edges
            .as_ref()
            .expect("prepared Screen Edge pipeline");
        let device = &self.gpu.device;
        unsafe {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                pipeline.layout,
                0,
                &[self.bindings.uniform, self.bindings.surface],
                &[],
            );
            device.cmd_draw(cmd, 3, 1, 0, 0);
        }
    }
}

fn screen_edges_pipeline(
    gpu: Rc<Gpu>,
    bindings: &Bindings,
    anti_aliasing: AntiAliasing,
) -> Result<Pipeline> {
    Pipeline::without_depth_access(
        gpu,
        &[bindings.uniform_layout, bindings.sampled_layout],
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/screen_edges.spv")),
            vertex: c"vs_screen_edges",
            fragment: Some(c"fs_screen_edges"),
            input: vk::PipelineVertexInputStateCreateInfo::default(),
            colors: &[HDR_FORMAT],
            depth: true,
            blend: Blend::SourceOver,
            anti_aliasing,
        },
    )
}
