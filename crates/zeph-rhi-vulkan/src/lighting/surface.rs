use std::rc::Rc;

use anyhow::{Context, Result};
use zeph_rhi::AntiAliasing;

use crate::{context::Gpu, pipeline::Pipeline};

use super::{Bindings, GeometryPass, geometry_pipeline};

pub(super) struct SurfacePipelines {
    pub surface: Pipeline,
    pub shade: Pipeline,
}

impl SurfacePipelines {
    pub fn new(gpu: Rc<Gpu>, bindings: &Bindings, anti_aliasing: AntiAliasing) -> Result<Self> {
        let surface = geometry_pipeline(
            gpu.clone(),
            bindings,
            GeometryPass::Surface,
            AntiAliasing::Off,
        )
        .context("create Vulkan SSAO surface pipeline")?;
        let shade = geometry_pipeline(gpu, bindings, GeometryPass::ShadeAo, anti_aliasing)
            .context("create Vulkan SSAO lighting pipeline")?;
        Ok(Self { surface, shade })
    }
}
