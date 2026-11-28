use super::{
    AsciiPass, Extent, GpuDiagnostics, RenderDevice, Targets, WgpuViewport, motion, temporal,
};

/// Owned viewport resources for handoff between threads using the same wgpu device and queue.
pub struct PreparedWgpuViewport {
    render: RenderDevice<()>,
    targets: Targets,
    extent: Extent,
    premultiply: Option<wgpu::RenderPipeline>,
    diagnostics: GpuDiagnostics,
    motion_supported: bool,
    motion: Option<motion::MotionDebug>,
    temporal: Option<Box<temporal::Temporal>>,
    ascii: Option<AsciiPass>,
}

impl WgpuViewport {
    pub fn into_prepared(self) -> PreparedWgpuViewport {
        let Self {
            render,
            targets,
            extent,
            premultiply,
            diagnostics,
            motion_supported,
            motion,
            temporal,
            ascii,
        } = self;
        PreparedWgpuViewport {
            render: render.into_prepared(),
            targets,
            extent,
            premultiply,
            diagnostics,
            motion_supported,
            motion,
            temporal,
            ascii,
        }
    }
}

impl PreparedWgpuViewport {
    pub fn into_viewport(self) -> WgpuViewport {
        let Self {
            render,
            targets,
            extent,
            premultiply,
            diagnostics,
            motion_supported,
            motion,
            temporal,
            ascii,
        } = self;
        WgpuViewport {
            render: render.into_render_device(),
            targets,
            extent,
            premultiply,
            diagnostics,
            motion_supported,
            motion,
            temporal,
            ascii,
        }
    }
}
