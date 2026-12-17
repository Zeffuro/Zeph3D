mod static_depth;

use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    AntiAliasing, Frame, LOCAL_SHADOW_ATLAS_COLUMNS, LOCAL_SHADOW_ATLAS_ROWS,
    LOCAL_SHADOW_TILE_SIZE, LightingFrame, LocalShadowCache, LocalShadowUpdate, SHADOW_SIZE,
};

use crate::{
    commands::{LOCAL_SHADOW_PASS, PassTimer},
    context::{DEPTH_FORMAT, Gpu},
    image::Image,
    multisample,
    pipeline::Pipeline,
    presentation::subresource,
};

use super::{
    Bindings, DrawStreams, GeometryPass, Lighting, Materials, VERTEX_OFFSET, geometry_pipeline,
};
use static_depth::StaticDepth;

fn shadow_usage() -> vk::ImageUsageFlags {
    vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED
}

pub(super) struct Shadows {
    single: ShadowTarget,
    cascades: Option<ShadowTarget>,
    local: Option<ShadowTarget>,
    static_depth: Option<StaticDepth>,
    copy_local: bool,
    local_update: LocalShadowUpdate,
    pub(super) local_cache: LocalShadowCache,
}

pub(super) struct ShadowTarget {
    pub image: Image,
    pipeline: Pipeline,
    extent: vk::Extent2D,
}

impl ShadowTarget {
    fn new(
        gpu: &Rc<Gpu>,
        bindings: &Bindings,
        extent: vk::Extent2D,
        pass: GeometryPass,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self> {
        let image = Image::new(
            gpu.clone(),
            extent,
            DEPTH_FORMAT,
            usage,
            subresource(vk::ImageAspectFlags::DEPTH),
        )
        .with_context(|| format!("create Vulkan {pass:?} depth target"))?;
        let pipeline = geometry_pipeline(gpu.clone(), bindings, pass, AntiAliasing::Off)
            .with_context(|| format!("create Vulkan {pass:?} pipeline"))?;
        Ok(Self {
            image,
            pipeline,
            extent,
        })
    }
}

impl Shadows {
    pub fn new(gpu: &Rc<Gpu>, bindings: &Bindings) -> Result<Self> {
        Ok(Self {
            single: ShadowTarget::new(
                gpu,
                bindings,
                atlas_extent(SHADOW_SIZE, 1, 1),
                GeometryPass::Shadow,
                shadow_usage(),
            )?,
            cascades: None,
            local: None,
            static_depth: None,
            copy_local: false,
            local_update: LocalShadowUpdate::Redraw,
            local_cache: LocalShadowCache::default(),
        })
    }

    pub fn prepare(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &mut Bindings,
        frame: &LightingFrame<'_>,
    ) -> Result<()> {
        if frame.uses_cascaded_shadows() && self.cascades.is_none() {
            let side = zeph_rhi::cascade_tile_size();
            let limits = gpu.physical_limits();
            anyhow::ensure!(
                2 * side <= limits.max_framebuffer_width
                    && side <= limits.max_framebuffer_height
                    && side
                        <= limits.max_viewport_dimensions[0].min(limits.max_viewport_dimensions[1])
                    && (2 * side) as f32 <= limits.viewport_bounds_range[1],
                "directional atlas exceeds adapter limit, use ZEPH_CASCADE_SIZE=1024"
            );
            self.cascades = Some(ShadowTarget::new(
                gpu,
                bindings,
                atlas_extent(side, 2, 1),
                GeometryPass::ShadowFar,
                shadow_usage(),
            )?);
        }
        if frame.uses_local_shadows() && self.local.is_none() {
            let extent = atlas_extent(
                LOCAL_SHADOW_TILE_SIZE,
                LOCAL_SHADOW_ATLAS_COLUMNS,
                LOCAL_SHADOW_ATLAS_ROWS,
            );
            let mut usage = shadow_usage();
            self.copy_local = StaticDepth::supported(gpu, extent, usage);
            if self.copy_local {
                usage |= vk::ImageUsageFlags::TRANSFER_DST;
            }
            self.local = Some(ShadowTarget::new(
                gpu,
                bindings,
                extent,
                GeometryPass::LocalShadow,
                usage,
            )?);
        }
        let sun = self.directional(frame).image.view;
        let local = if frame.uses_local_shadows() {
            self.local().image.view
        } else {
            sun
        };
        bindings.set_shadow(sun);
        bindings.set_local_shadow(local);
        Ok(())
    }

    pub fn directional(&self, frame: &LightingFrame<'_>) -> &ShadowTarget {
        if frame.uses_cascaded_shadows() {
            self.cascades.as_ref().expect("cascade atlas was prepared")
        } else {
            &self.single
        }
    }

    pub fn local(&self) -> &ShadowTarget {
        self.local
            .as_ref()
            .expect("local shadow atlas was prepared")
    }
}

impl Lighting {
    #[cfg(test)]
    pub(crate) fn local_shadow_update(&self) -> LocalShadowUpdate {
        self.shadows.local_update
    }

    pub fn prepare_local_shadow_update(&mut self, frame: Frame<'_>) -> Result<LocalShadowUpdate> {
        let shadows = &mut self.shadows;
        let mut update = if shadows.copy_local {
            shadows.local_cache.begin_frame_with_static_depth(frame)
        } else if shadows.local_cache.begin_frame(frame) {
            LocalShadowUpdate::Reuse
        } else {
            LocalShadowUpdate::Redraw
        };
        if update == LocalShadowUpdate::Seed && shadows.static_depth.is_none() {
            match StaticDepth::new(self.gpu.clone(), shadows.local().extent) {
                Ok(depth) => shadows.static_depth = Some(depth),
                Err(error)
                    if error.downcast_ref::<vk::Result>().is_some_and(|result| {
                        matches!(
                            *result,
                            vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                                | vk::Result::ERROR_OUT_OF_HOST_MEMORY
                        )
                    }) =>
                {
                    shadows.copy_local = false;
                    shadows.local_cache.begin_frame(frame);
                    update = LocalShadowUpdate::Redraw;
                }
                Err(error) => return Err(error),
            }
        }
        if update == LocalShadowUpdate::Redraw {
            shadows.static_depth = None;
        }
        shadows.local_update = update;
        Ok(update)
    }

    pub(super) fn record_shadow(
        &self,
        cmd: vk::CommandBuffer,
        timer: PassTimer<'_>,
        frame: &LightingFrame<'_>,
        materials: Option<(&Materials, [vk::Buffer; 3])>,
        streams: &DrawStreams<'_>,
        local: bool,
    ) {
        let device = &self.gpu.device;
        let (target, columns, tile_size, tiles, slot) = if local {
            (
                self.shadows.local(),
                LOCAL_SHADOW_ATLAS_COLUMNS,
                LOCAL_SHADOW_TILE_SIZE,
                frame.local_shadow_face_count(),
                LOCAL_SHADOW_PASS,
            )
        } else {
            let tiles = if frame.needs_directional_shadow_depth() {
                1 + u32::from(frame.uses_cascaded_shadows())
            } else {
                0
            };
            let target = self.shadows.directional(frame);
            (target, 2, target.extent.height, tiles, 0)
        };
        let uniform = [self.bindings.uniform];
        timer.start(slot);
        let mut depth =
            multisample::depth_attachment(target.image.view, vk::AttachmentStoreOp::STORE);
        if local
            && matches!(
                self.shadows.local_update,
                LocalShadowUpdate::Seed | LocalShadowUpdate::Restore
            )
        {
            let cached = self
                .shadows
                .static_depth
                .as_ref()
                .expect("static local depth");
            if self.shadows.local_update == LocalShadowUpdate::Seed {
                self.record_static_local_depth(cmd, cached, target.extent, streams, tiles);
            }
            cached.restore(device, cmd, target.image.handle);
            depth.load_op = vk::AttachmentLoadOp::LOAD;
        }
        let info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D::default().extent(target.extent))
            .layer_count(1)
            .depth_attachment(&depth);
        let vertices = frame.vertices.len() as u32;
        unsafe { device.cmd_begin_rendering(cmd, &info) };
        for tile in 0..tiles {
            let (pipeline, pass, instance) = if local {
                (&target.pipeline, GeometryPass::LocalShadow, tile)
            } else if tile == 0 {
                (&self.shadows.single.pipeline, GeometryPass::Shadow, 0)
            } else {
                (&target.pipeline, GeometryPass::ShadowFar, 0)
            };
            shadow_tile(device, cmd, columns, tile_size, tile);
            if vertices > 0 {
                let bind_point = vk::PipelineBindPoint::GRAPHICS;
                unsafe {
                    device.cmd_bind_pipeline(cmd, bind_point, pipeline.handle);
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        bind_point,
                        pipeline.layout,
                        0,
                        &uniform,
                        &[],
                    );
                    device.cmd_bind_vertex_buffers(
                        cmd,
                        0,
                        &[self.inputs.buffer.handle()],
                        &[VERTEX_OFFSET],
                    );
                    device.cmd_draw(cmd, vertices, 1, 0, instance);
                }
            }
            if let Some((materials, buffers)) = materials {
                materials.record_batch(cmd, pass, &uniform, (buffers, None), false, instance);
            }
            self.record_indexed(cmd, pass, &uniform, streams, tile);
        }
        unsafe { device.cmd_end_rendering(cmd) };
        timer.end(slot);
    }

    fn record_static_local_depth(
        &self,
        cmd: vk::CommandBuffer,
        cached: &StaticDepth,
        extent: vk::Extent2D,
        streams: &DrawStreams<'_>,
        tiles: u32,
    ) {
        let device = &self.gpu.device;
        cached.begin_seed(device, cmd);
        let depth = multisample::depth_attachment(cached.image.view, vk::AttachmentStoreOp::STORE);
        let info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D::default().extent(extent))
            .layer_count(1)
            .depth_attachment(&depth);
        unsafe { device.cmd_begin_rendering(cmd, &info) };
        for tile in 0..tiles {
            shadow_tile(
                device,
                cmd,
                LOCAL_SHADOW_ATLAS_COLUMNS,
                LOCAL_SHADOW_TILE_SIZE,
                tile,
            );
            self.record_static_shadow_tile(cmd, streams, tile);
        }
        unsafe { device.cmd_end_rendering(cmd) };
        cached.end_seed(device, cmd);
    }
}

fn shadow_tile(device: &ash::Device, cmd: vk::CommandBuffer, columns: u32, size: u32, tile: u32) {
    let offset = vk::Offset2D {
        x: (tile % columns * size) as i32,
        y: (tile / columns * size) as i32,
    };
    let viewport = vk::Viewport::default()
        .x(offset.x as f32)
        .y(offset.y as f32)
        .width(size as f32)
        .height(size as f32)
        .max_depth(1.0);
    let area = vk::Rect2D::default()
        .offset(offset)
        .extent(atlas_extent(size, 1, 1));
    unsafe {
        device.cmd_set_viewport(cmd, 0, &[viewport]);
        device.cmd_set_scissor(cmd, 0, &[area]);
    }
}

fn atlas_extent(tile_size: u32, columns: u32, rows: u32) -> vk::Extent2D {
    vk::Extent2D {
        width: columns * tile_size,
        height: rows * tile_size,
    }
}
