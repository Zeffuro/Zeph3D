use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    AntiAliasing, LOCAL_SHADOW_ATLAS_COLUMNS, LOCAL_SHADOW_ATLAS_ROWS, LOCAL_SHADOW_TILE_SIZE,
    LightingFrame, LocalShadowCache, SHADOW_SIZE,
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

pub(super) struct Shadows {
    single: ShadowTarget,
    cascades: Option<ShadowTarget>,
    local: Option<ShadowTarget>,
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
    ) -> Result<Self> {
        let image = Image::new(
            gpu.clone(),
            extent,
            DEPTH_FORMAT,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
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
            )?,
            cascades: None,
            local: None,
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
            self.cascades = Some(ShadowTarget::new(
                gpu,
                bindings,
                atlas_extent(SHADOW_SIZE, 2, 1),
                GeometryPass::ShadowFar,
            )?);
        }
        if frame.uses_local_shadows() && self.local.is_none() {
            self.local = Some(ShadowTarget::new(
                gpu,
                bindings,
                atlas_extent(
                    LOCAL_SHADOW_TILE_SIZE,
                    LOCAL_SHADOW_ATLAS_COLUMNS,
                    LOCAL_SHADOW_ATLAS_ROWS,
                ),
                GeometryPass::LocalShadow,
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
            (
                self.shadows.directional(frame),
                2,
                SHADOW_SIZE,
                1 + u32::from(frame.uses_cascaded_shadows()),
                0,
            )
        };
        let uniform = [self.bindings.uniform];
        let depth = multisample::depth_attachment(target.image.view, vk::AttachmentStoreOp::STORE);
        let info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D::default().extent(target.extent))
            .layer_count(1)
            .depth_attachment(&depth);
        timer.start(slot);
        unsafe { device.cmd_begin_rendering(cmd, &info) };
        for tile in 0..tiles {
            let (pipeline, pass, instance) = if local {
                (&target.pipeline, GeometryPass::LocalShadow, tile)
            } else if tile == 0 {
                (&self.shadows.single.pipeline, GeometryPass::Shadow, 0)
            } else {
                (&target.pipeline, GeometryPass::ShadowFar, 0)
            };
            let offset = vk::Offset2D {
                x: (tile % columns * tile_size) as i32,
                y: (tile / columns * tile_size) as i32,
            };
            let viewport = vk::Viewport::default()
                .x(offset.x as f32)
                .y(offset.y as f32)
                .width(tile_size as f32)
                .height(tile_size as f32)
                .max_depth(1.0);
            let area = vk::Rect2D::default()
                .offset(offset)
                .extent(atlas_extent(tile_size, 1, 1));
            unsafe {
                device.cmd_set_viewport(cmd, 0, &[viewport]);
                device.cmd_set_scissor(cmd, 0, &[area]);
                if streams.indexed.is_some() {
                    self.record_indexed(cmd, pass, &uniform, streams, tile);
                    continue;
                }
                let bind_point = vk::PipelineBindPoint::GRAPHICS;
                device.cmd_bind_pipeline(cmd, bind_point, pipeline.handle);
                device.cmd_bind_descriptor_sets(cmd, bind_point, pipeline.layout, 0, &uniform, &[]);
                device.cmd_bind_vertex_buffers(
                    cmd,
                    0,
                    &[self.inputs.buffer.handle()],
                    &[VERTEX_OFFSET],
                );
                device.cmd_draw(cmd, frame.vertices.len() as u32, 1, 0, instance);
            }
            if let Some((materials, buffers)) = materials {
                materials.record_batch(cmd, pass, &uniform, buffers, false, instance);
            }
        }
        unsafe { device.cmd_end_rendering(cmd) };
        timer.end(slot);
    }
}

fn atlas_extent(tile_size: u32, columns: u32, rows: u32) -> vk::Extent2D {
    vk::Extent2D {
        width: columns * tile_size,
        height: rows * tile_size,
    }
}
