mod resources;

use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    AntiAliasing, Frame, LightingFrame, LightingResource, LightingStage, LightingVertex,
    SHADOW_SIZE, Transition, lighting_resource, lighting_steps,
};

use crate::{
    commands::{PassTimer, image_barrier, image_scope},
    context::{DEPTH_FORMAT, Gpu},
    image::Image,
    multisample::{self, HDR_FORMAT},
    pipeline::{Graphics, Pipeline},
    presentation::subresource,
    target::{Destination, DrawTarget},
};

use resources::{Bindings, EnvironmentUpload, Inputs, VERTEX_OFFSET};

const SHADOW_EXTENT: vk::Extent2D = vk::Extent2D {
    width: SHADOW_SIZE,
    height: SHADOW_SIZE,
};

struct Target {
    extent: vk::Extent2D,
    format: vk::SurfaceFormatKHR,
    hdr: Image,
    multisampled_hdr: Option<Image>,
    resolve: Pipeline,
}

pub(crate) struct Lighting {
    target: Option<Target>,
    shadow_pipeline: Pipeline,
    shade_pipeline: Pipeline,
    bindings: Bindings,
    inputs: Inputs,
    shadow: Image,
    environment: Image,
    environment_upload: Option<EnvironmentUpload>,
    environment_submitted: bool,
    gpu: Rc<Gpu>,
    anti_aliasing: AntiAliasing,
}

impl Lighting {
    pub fn new(gpu: Rc<Gpu>, anti_aliasing: AntiAliasing) -> Result<Self> {
        let shadow = Image::new(
            gpu.clone(),
            SHADOW_EXTENT,
            DEPTH_FORMAT,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
            subresource(vk::ImageAspectFlags::DEPTH),
        )
        .context("create Vulkan lighting shadow map")?;
        let (environment, upload) = EnvironmentUpload::new(gpu.clone())?;
        let inputs = Inputs::new(gpu.clone()).context("allocate Vulkan lighting inputs")?;
        let bindings = Bindings::new(gpu.clone(), &inputs, &shadow, &environment)
            .context("allocate Vulkan lighting descriptor bindings")?;
        let shadow_pipeline = geometry_pipeline(gpu.clone(), &bindings, true, AntiAliasing::Off)
            .context("create Vulkan shadow pipeline")?;
        let shade_pipeline = geometry_pipeline(gpu.clone(), &bindings, false, anti_aliasing)
            .context("create Vulkan HDR lighting pipeline")?;
        Ok(Self {
            target: None,
            shadow_pipeline,
            shade_pipeline,
            bindings,
            inputs,
            shadow,
            environment,
            environment_upload: Some(upload),
            environment_submitted: false,
            gpu,
            anti_aliasing,
        })
    }

    pub fn on_wait(&mut self, extent: vk::Extent2D, format: vk::SurfaceFormatKHR) {
        if self.environment_submitted {
            self.environment_upload = None;
        }
        if self
            .target
            .as_ref()
            .is_some_and(|target| target.extent != extent || target.format != format)
        {
            self.target = None;
        }
    }

    pub fn prepare(
        &mut self,
        extent: vk::Extent2D,
        format: vk::SurfaceFormatKHR,
        frame: LightingFrame<'_>,
    ) -> Result<()> {
        if self.target.is_none() {
            let hdr = Image::new(
                self.gpu.clone(),
                extent,
                HDR_FORMAT,
                vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
                subresource(vk::ImageAspectFlags::COLOR),
            )
            .context("create Vulkan HDR lighting target")?;
            let multisampled_hdr =
                multisample::color_image(self.gpu.clone(), extent, HDR_FORMAT, self.anti_aliasing)?;
            let resolve = Pipeline::new(
                self.gpu.clone(),
                &[self.bindings.uniform_layout, self.bindings.resolve_layout],
                Graphics {
                    shader: include_bytes!(concat!(env!("OUT_DIR"), "/tonemap.spv")),
                    vertex: c"vs_resolve",
                    fragment: Some(c"fs_resolve"),
                    input: vk::PipelineVertexInputStateCreateInfo::default(),
                    color: Some(format.format),
                    depth: false,
                    anti_aliasing: AntiAliasing::Off,
                },
            )
            .context("create Vulkan tone-map resolve pipeline")?;
            self.bindings.set_hdr(hdr.view);
            self.target = Some(Target {
                extent,
                format,
                hdr,
                multisampled_hdr,
                resolve,
            });
        }
        self.inputs
            .write(frame, needs_srgb_encoding(format))
            .context("upload Vulkan lighting uniforms and geometry")
    }

    pub fn on_submit(&mut self) {
        self.environment_submitted = true;
    }

    pub fn record(
        &self,
        cmd: vk::CommandBuffer,
        output: DrawTarget<'_>,
        frame: Frame<'_>,
        timer: PassTimer<'_>,
    ) {
        let device = &self.gpu.device;
        if let Some(upload) = &self.environment_upload {
            upload.record(device, cmd, self.environment.handle);
        }
        let vertices = frame
            .lighting
            .expect("lighting frame was selected")
            .vertices
            .len() as u32;
        let target = self.target.as_ref().expect("lighting target was prepared");
        let offscreen = output.offscreen();
        for (stage, planned) in lighting_steps(offscreen) {
            if stage == LightingStage::Readback && matches!(output.destination, Destination::Retain)
            {
                continue;
            }
            let mut barriers = [vk::ImageMemoryBarrier2::default(); 5];
            let mut count = 0;
            for transition in planned {
                if transition.after != zeph_rhi::Usage::TransferDestination {
                    barriers[count] = self.barrier(transition, output, target);
                    count += 1;
                }
            }
            if stage == LightingStage::Shade
                && let Some(hdr) = &target.multisampled_hdr
            {
                barriers[count] = multisample::color_barrier(hdr);
                count += 1;
            }
            if count > 0 {
                let info = vk::DependencyInfo::default().image_memory_barriers(&barriers[..count]);
                unsafe { device.cmd_pipeline_barrier2(cmd, &info) };
            }
            let (index, pipeline, extent, color, depth, sampled) = match stage {
                LightingStage::Shadow => (
                    0,
                    &self.shadow_pipeline,
                    SHADOW_EXTENT,
                    None,
                    Some(multisample::depth_attachment(
                        self.shadow.view,
                        vk::AttachmentStoreOp::STORE,
                    )),
                    None,
                ),
                LightingStage::Shade => (
                    1,
                    &self.shade_pipeline,
                    output.extent,
                    Some(multisample::color_attachment(
                        target.hdr.view,
                        target.multisampled_hdr.as_ref(),
                        frame.clear,
                    )),
                    Some(multisample::depth_attachment(
                        output.raster.depth.view,
                        vk::AttachmentStoreOp::DONT_CARE,
                    )),
                    Some(self.bindings.shade),
                ),
                LightingStage::ToneMap => (
                    2,
                    &target.resolve,
                    output.extent,
                    Some(
                        vk::RenderingAttachmentInfo::default()
                            .image_view(output.color_view)
                            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .load_op(vk::AttachmentLoadOp::DONT_CARE)
                            .store_op(vk::AttachmentStoreOp::STORE),
                    ),
                    None,
                    Some(self.bindings.resolve),
                ),
                LightingStage::Present => continue,
                LightingStage::Readback => {
                    output.copy_to_host(device, cmd);
                    continue;
                }
            };
            let area = vk::Rect2D::default().extent(extent);
            let viewport = vk::Viewport::default()
                .width(extent.width as f32)
                .height(extent.height as f32)
                .max_depth(1.0);
            let mut info = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1)
                .color_attachments(color.as_slice());
            if let Some(depth) = &depth {
                info = info.depth_attachment(depth);
            }
            let sets = [self.bindings.uniform, sampled.unwrap_or_default()];
            let set_count = 1 + usize::from(sampled.is_some());
            let resolve = matches!(stage, LightingStage::ToneMap);
            timer.start(index);
            unsafe {
                device.cmd_begin_rendering(cmd, &info);
                device.cmd_set_viewport(cmd, 0, &[viewport]);
                device.cmd_set_scissor(cmd, 0, &[area]);
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::GRAPHICS,
                    pipeline.layout,
                    0,
                    &sets[..set_count],
                    &[],
                );
                if !resolve {
                    device.cmd_bind_vertex_buffers(
                        cmd,
                        0,
                        &[self.inputs.buffer.handle()],
                        &[VERTEX_OFFSET],
                    );
                }
                device.cmd_draw(cmd, if resolve { 3 } else { vertices }, 1, 0, 0);
                device.cmd_end_rendering(cmd);
            }
            timer.end(index);
        }
    }

    fn barrier(
        &self,
        transition: &Transition,
        output: DrawTarget<'_>,
        target: &Target,
    ) -> vk::ImageMemoryBarrier2<'static> {
        use vk::{
            AccessFlags2 as Access, ImageAspectFlags as Aspect, PipelineStageFlags2 as Stage,
        };

        let resource = lighting_resource(output.offscreen(), transition.resource)
            .expect("lighting graph resource has a Vulkan binding");
        let (image, aspect) = match resource {
            LightingResource::Shadow => (self.shadow.handle, Aspect::DEPTH),
            LightingResource::Hdr => (target.hdr.handle, Aspect::COLOR),
            LightingResource::Depth => (output.raster.depth.handle, Aspect::DEPTH),
            LightingResource::Environment => (self.environment.handle, Aspect::COLOR),
            LightingResource::Output => return output.image_transition(transition),
            LightingResource::Readback => unreachable!("buffer transition handled by readback"),
        };
        let (old_layout, mut src_stage, mut src_access) = image_scope(transition.before);
        let (layout, dst_stage, dst_access) = image_scope(Some(transition.after));
        if transition.before.is_none() {
            // These allocations survive the discard at the start of the next lighting frame.
            if matches!(resource, LightingResource::Shadow | LightingResource::Depth) {
                src_stage |= Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS;
                src_access |= Access::DEPTH_STENCIL_ATTACHMENT_WRITE;
            }
            if matches!(resource, LightingResource::Hdr) {
                src_stage |= Stage::COLOR_ATTACHMENT_OUTPUT;
                src_access |= Access::COLOR_ATTACHMENT_WRITE;
            }
            if matches!(resource, LightingResource::Shadow | LightingResource::Hdr) {
                src_stage |= Stage::FRAGMENT_SHADER;
                src_access |= Access::SHADER_SAMPLED_READ;
            }
        }
        let mut barrier = image_barrier(image, aspect);
        if matches!(resource, LightingResource::Environment) {
            barrier = barrier.subresource_range(
                subresource(aspect)
                    .level_count(zeph_rhi::ENVIRONMENT_LEVELS)
                    .layer_count(zeph_rhi::ENVIRONMENT_LAYERS),
            );
        }
        barrier
            .old_layout(old_layout)
            .new_layout(layout)
            .src_stage_mask(src_stage)
            .src_access_mask(src_access)
            .dst_stage_mask(dst_stage)
            .dst_access_mask(dst_access)
    }
}

fn geometry_pipeline(
    gpu: Rc<Gpu>,
    bindings: &Bindings,
    shadow: bool,
    anti_aliasing: AntiAliasing,
) -> Result<Pipeline> {
    let vertex = [vk::VertexInputBindingDescription::default()
        .stride(size_of::<LightingVertex>() as u32)
        .input_rate(vk::VertexInputRate::VERTEX)];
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
    ];
    let layouts = [bindings.uniform_layout, bindings.shade_layout];
    let (vertex_name, fragment, color, layout_count, attribute_count) = if shadow {
        (c"vs_shadow", None, None, 1, 1)
    } else {
        (
            c"vs_lit",
            Some(c"fs_lit"),
            Some(HDR_FORMAT),
            2,
            attributes.len(),
        )
    };
    Pipeline::new(
        gpu,
        &layouts[..layout_count],
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/lighting.spv")),
            vertex: vertex_name,
            fragment,
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&vertex)
                .vertex_attribute_descriptions(&attributes[..attribute_count]),
            color,
            depth: true,
            anti_aliasing,
        },
    )
}

fn needs_srgb_encoding(format: vk::SurfaceFormatKHR) -> bool {
    format.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
        && !matches!(
            format.format,
            vk::Format::B8G8R8A8_SRGB
                | vk::Format::R8G8B8A8_SRGB
                | vk::Format::A8B8G8R8_SRGB_PACK32
                | vk::Format::R8G8B8_SRGB
                | vk::Format::B8G8R8_SRGB
        )
}
