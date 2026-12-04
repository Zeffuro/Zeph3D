use ash::vk;
use zeph_rhi::{Draw, DrawTexture, Frame, RasterPlan, RasterStage, TEXTURE_SET, Transition, Usage};

use crate::{
    multisample,
    oit::OitTargets,
    pipeline::MATERIAL_UV_BINDING,
    radiance_2d::receives_lighting,
    target::{Destination, DrawTarget, transition_image},
    visibility::IndexedDraw,
};

use super::Commands;

impl Commands {
    pub(super) fn record_basic(
        &self,
        target: DrawTarget<'_>,
        frame: Frame<'_>,
        plan: &RasterPlan,
        indexed: Option<&IndexedDraw<'_>>,
        oit: Option<&OitTargets>,
    ) {
        for (stage, transitions) in plan.steps() {
            match stage {
                RasterStage::Upload => {} // Host writes finish before queue submission.
                RasterStage::Cull => unreachable!("Vulkan CPU culling has already run"),
                RasterStage::Draw => {
                    self.transition(target, plan, transitions, oit);
                    self.record_draw(target, frame, indexed, oit, plan);
                }
                RasterStage::WeightedAccumulation => {
                    self.transition(target, plan, transitions, oit);
                    let device = &self.gpu.device;
                    let indexed = indexed.expect("weighted transparency requires indexed geometry");
                    oit.expect("prepared weighted targets").accumulate(
                        device,
                        self.command,
                        &target.raster.depth,
                        || {
                            indexed.record_blend(
                                device,
                                self.command,
                                self.draw_descriptors.prepared_sets(),
                            );
                        },
                    );
                }
                RasterStage::WeightedResolve => {
                    self.transition(target, plan, transitions, oit);
                    let color = self
                        .fxaa
                        .as_ref()
                        .map_or(target.color_view, |fxaa| fxaa.image.view);
                    oit.expect("prepared weighted targets").resolve(
                        &self.gpu.device,
                        self.command,
                        color,
                    );
                    if self.fxaa.is_none() {
                        self.timer().end(0);
                    }
                }
                RasterStage::Fxaa => {
                    self.transition(target, plan, transitions, oit);
                    let fxaa = self.fxaa.as_ref().expect("prepared FXAA filter");
                    fxaa.record(
                        &self.gpu.device,
                        self.command,
                        target.color_view,
                        false,
                        || {},
                    );
                    if !plan.has_overlay() || target.ascii.is_some() {
                        self.timer().end(0);
                    }
                }
                RasterStage::Overlay => {
                    self.transition(target, plan, transitions, oit);
                    self.record_screen_overlays(target, frame, plan);
                    self.timer().end(0);
                }
                RasterStage::Ascii => {
                    self.transition(target, plan, transitions, oit);
                    target
                        .ascii
                        .expect("prepared ASCII output")
                        .record(&self.gpu.device, self.command);
                    self.timer().end_ascii();
                }
                RasterStage::AsciiOverlay => {
                    self.transition(target, plan, transitions, oit);
                    let mut prepared = self.draw_descriptors.prepared_stream(frame);
                    let draws = frame.stream_draws().iter().copied().filter_map(|draw| {
                        let texture = draw
                            .raster_texture()
                            .map(|_| prepared.next().expect("draw descriptors were prepared")[0]);
                        draw.is_screen_overlay().then_some((draw, texture))
                    });
                    self.ascii_overlay
                        .as_ref()
                        .expect("prepared ASCII overlays")
                        .record(
                            target.ascii.expect("prepared ASCII output"),
                            self.command,
                            self.vertices.handle(),
                            draws,
                        );
                }
                RasterStage::Premultiply => unreachable!("viewport output uses wgpu"),
                RasterStage::Output => {
                    target.record_overlay(&self.gpu.device, self.command);
                    self.transition(target, plan, transitions, oit);
                    if matches!(target.destination, Destination::Readback(_)) {
                        target.copy_to_host(&self.gpu.device, self.command);
                    }
                }
            }
        }
    }

    fn transition(
        &self,
        target: DrawTarget<'_>,
        plan: &RasterPlan,
        transitions: &[Transition],
        oit: Option<&OitTargets>,
    ) {
        let mut barriers = [vk::ImageMemoryBarrier2::default(); 4];
        let mut count = 0;
        for transition in transitions {
            if Some(transition.resource) == plan.fxaa_source() {
                barriers[count] = self
                    .fxaa
                    .as_ref()
                    .expect("prepared FXAA source")
                    .transition(transition);
                count += 1;
            } else if Some(transition.resource) == plan.multisampled_color() {
                let color = target
                    .raster
                    .multisampled_color
                    .as_ref()
                    .expect("prepared multisample color");
                barriers[count] = if transition.before.is_none() {
                    multisample::color_barrier(color)
                } else {
                    transition_image(color.handle, vk::ImageAspectFlags::COLOR, transition, false)
                };
                count += 1;
            } else if let Some(resource) = plan.weighted_resource(transition.resource) {
                barriers[count] = oit
                    .expect("prepared weighted targets")
                    .transition(resource, transition);
                count += 1;
            } else if Some(transition.resource) == plan.ascii_cells() {
                barriers[count] = target.ascii_transition(transition);
                count += 1;
            } else if Some(transition.resource) == plan.ascii_depth() {
                barriers[count] = target.depth_transition(transition);
                count += 1;
            } else if matches!(
                transition.after,
                Usage::ColorAttachment
                    | Usage::ResolveDestination
                    | Usage::DepthAttachment
                    | Usage::DepthTest
                    | Usage::TransferSource
                    | Usage::Present
            ) {
                barriers[count] = target.image_transition(transition);
                count += 1;
            }
        }
        unsafe {
            self.gpu.device.cmd_pipeline_barrier2(
                self.command,
                &vk::DependencyInfo::default().image_memory_barriers(&barriers[..count]),
            );
        }
    }

    fn record_draw(
        &self,
        target: DrawTarget<'_>,
        frame: Frame<'_>,
        indexed: Option<&IndexedDraw<'_>>,
        oit: Option<&OitTargets>,
        plan: &RasterPlan,
    ) {
        let device = &self.gpu.device;
        let cmd = self.command;
        let timer = self.timer();
        if frame.radiance_2d.is_none() {
            timer.start(0);
        }
        let fxaa = self.fxaa.as_ref();
        let overlays = plan.has_overlay();
        let color_view = fxaa.map_or(target.color_view, |fxaa| fxaa.image.view);
        let multisampled = plan.multisampled_color().map(|_| {
            target
                .raster
                .multisampled_color
                .as_ref()
                .expect("prepared multisample color")
        });
        let colors = [if let Some(oit) = oit {
            oit.opaque_attachment(frame.clear)
        } else if plan.resolves_after_overlay() {
            multisample::color_attachment(multisampled.unwrap().view, None, frame.clear)
        } else {
            multisample::color_attachment(color_view, multisampled, frame.clear)
        }];
        let depth = multisample::depth_attachment(
            target.raster.depth.view,
            if oit.is_some()
                || (overlays && frame.visibility.is_none() && target.ascii.is_none())
                || target.samples_depth()
            {
                vk::AttachmentStoreOp::STORE
            } else {
                vk::AttachmentStoreOp::DONT_CARE
            },
        );
        let area = vk::Rect2D::default().extent(target.extent);
        let rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&colors)
            .depth_attachment(&depth);
        let viewport = vk::Viewport::default()
            .width(target.extent.width as f32)
            .height(target.extent.height as f32)
            .max_depth(1.0);

        let descriptors = self.draw_descriptors.prepared_sets();
        unsafe {
            device.cmd_begin_rendering(cmd, &rendering);
            let stream = !frame.stream_draws().is_empty();
            if indexed.is_some() || stream {
                device.cmd_set_viewport(cmd, 0, &[viewport]);
                device.cmd_set_scissor(cmd, 0, &[area]);
            }
            if stream {
                self.record_vertices(target, frame, |draw| {
                    (!overlays || !draw.is_screen_overlay())
                        && (indexed.is_none() || !draw.is_standard_world_blend())
                });
            }
            if let Some(indexed) = indexed {
                indexed.record_solid(device, cmd, descriptors);
                if frame
                    .stream_draws()
                    .iter()
                    .copied()
                    .any(Draw::is_standard_world_blend)
                {
                    self.record_vertices(target, frame, Draw::is_standard_world_blend);
                }
                if oit.is_none() {
                    indexed.record_blend(device, cmd, descriptors);
                }
            }
            device.cmd_end_rendering(cmd);
        }
        if fxaa.is_none() && oit.is_none() && (!overlays || target.ascii.is_some()) {
            timer.end(0);
        }
    }

    fn record_screen_overlays(&self, target: DrawTarget<'_>, frame: Frame<'_>, plan: &RasterPlan) {
        let device = &self.gpu.device;
        let cmd = self.command;
        let multisampled = plan.multisampled_color().map(|_| {
            target
                .raster
                .multisampled_color
                .as_ref()
                .expect("prepared multisample color")
        });
        let colors = [
            multisample::color_attachment(target.color_view, multisampled, [0.0; 4])
                .load_op(vk::AttachmentLoadOp::LOAD),
        ];
        let depth = multisample::depth_attachment(
            target.raster.depth.view,
            vk::AttachmentStoreOp::DONT_CARE,
        )
        .load_op(if frame.visibility.is_some() {
            vk::AttachmentLoadOp::CLEAR
        } else {
            vk::AttachmentLoadOp::LOAD
        });
        let area = vk::Rect2D::default().extent(target.extent);
        let rendering = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&colors)
            .depth_attachment(&depth);
        unsafe { device.cmd_begin_rendering(cmd, &rendering) };
        self.record_vertices(target, frame, Draw::is_screen_overlay);
        unsafe { device.cmd_end_rendering(cmd) };
    }

    fn record_vertices(
        &self,
        target: DrawTarget<'_>,
        frame: Frame<'_>,
        includes: impl Fn(Draw) -> bool,
    ) {
        let device = &self.gpu.device;
        let cmd = self.command;
        let lit_sprite = frame.radiance_2d.map(|_| {
            self.radiance_2d
                .as_ref()
                .expect("prepared radiance cascades")
                .sprite()
        });
        unsafe {
            let draws = frame.stream_draws();
            if !draws.is_empty() {
                device.cmd_bind_vertex_buffers(cmd, 0, &[self.vertices.handle()], &[0]);
                if !frame.material_details.is_empty() {
                    let buffer = self
                        .material_details
                        .as_ref()
                        .expect("material detail buffer was prepared");
                    device.cmd_bind_vertex_buffers(cmd, 1, &[buffer.handle()], &[0]);
                }
                if !frame.material_uvs.is_empty() {
                    let buffer = self
                        .material_uvs
                        .as_ref()
                        .expect("material UV buffer was prepared");
                    device.cmd_bind_vertex_buffers(
                        cmd,
                        MATERIAL_UV_BINDING,
                        &[buffer.handle()],
                        &[0],
                    );
                }
            }
            let mut prepared = self.draw_descriptors.prepared_stream(frame);
            for (index, &draw) in draws.iter().enumerate() {
                let lit = lit_sprite.filter(|_| receives_lighting(draw));
                let (pipeline, count) = match draw.raster_texture() {
                    None if draw.is_particle() => (target.pipelines.particle(), 0),
                    None => (&target.pipelines.color, 0),
                    Some(
                        DrawTexture::WorldGuide
                        | DrawTexture::WorldSprite(_)
                        | DrawTexture::WorldCutoutSprite(_)
                        | DrawTexture::WorldAtlasSprite(_)
                        | DrawTexture::SolidMaterial { .. },
                    ) => {
                        unreachable!("HDR world draws require an HDR frame")
                    }
                    Some(
                        DrawTexture::ScreenOverlay(_)
                        | DrawTexture::FilteredScreenOverlay(_)
                        | DrawTexture::AtlasSprite(_),
                    ) => {
                        unreachable!("normalized raster texture")
                    }
                    Some(DrawTexture::Sprite(_)) => (
                        lit.map_or_else(
                            || target.pipelines.sprite(draw.alpha),
                            |(pipeline, _)| pipeline,
                        ),
                        1,
                    ),
                    Some(DrawTexture::Material { separate_uvs, .. }) => (
                        target.pipelines.material(draw.alpha, false, separate_uvs),
                        2,
                    ),
                    Some(DrawTexture::DetailedMaterial { separate_uvs, .. }) => {
                        (target.pipelines.material(draw.alpha, true, separate_uvs), 3)
                    }
                };
                let descriptors =
                    (count != 0).then(|| prepared.next().expect("draw descriptors were prepared"));
                if !includes(draw) {
                    continue;
                }
                let mut first_vertex = draw.first_vertex;
                let mut vertex_count = draw.vertex_count;
                if index == 0
                    && let Some(terrain) = frame.terrain
                {
                    let pipeline = target.pipelines.terrain();
                    let set = self
                        .terrain
                        .as_ref()
                        .expect("prepared terrain bindings")
                        .set();
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        pipeline.layout,
                        0,
                        &[set],
                        &[],
                    );
                    device.cmd_draw(cmd, terrain.vertices, 1, 0, 0);
                    first_vertex += terrain.vertices;
                    vertex_count -= terrain.vertices;
                    if vertex_count == 0 {
                        continue;
                    }
                }
                if let Some(surface) = frame.project_surface(draw) {
                    let kind = zeph_rhi::project_surface::SurfaceKind::from_draw(draw)
                        .expect("validated project surface draw");
                    self.project_surfaces.bind(
                        device,
                        cmd,
                        (target.format.format, target.pipelines.anti_aliasing()),
                        surface,
                        kind,
                        descriptors.map(|sets| sets[0]),
                    );
                    device.cmd_draw(cmd, vertex_count, 1, first_vertex, 0);
                    continue;
                }
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
                if let Some(descriptors) = descriptors {
                    let lit_sets;
                    let sets = if let Some((_, field)) = lit {
                        lit_sets = [descriptors[0], field];
                        &lit_sets[..]
                    } else {
                        &descriptors[..count]
                    };
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        pipeline.layout,
                        TEXTURE_SET,
                        sets,
                        &[],
                    );
                }
                device.cmd_draw(cmd, vertex_count, 1, first_vertex, 0);
            }
        }
    }
}
