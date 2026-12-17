mod composition;
mod effects;
mod geometry;
mod material_decals;
mod materials;
mod radiance_3d;
mod resources;
mod shadows;
mod surface;

use std::{ffi::CStr, rc::Rc};

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    AntiAliasing, Frame, HdrWorldSpriteMode, LightingFrame, LightingInputs, LightingPlan,
    LightingResource, LightingStage, TextureHandle, TextureSlots, Transition, Usage,
};

use crate::{
    commands::{PassTimer, image_barrier, image_scope},
    context::Gpu,
    fxaa::Fxaa,
    image::Image,
    multisample::{self, HDR_FORMAT},
    pipeline::{Blend, Graphics, Pipeline},
    presentation::subresource,
    screen_overlay::RuntimeOverlays,
    target::{DrawTarget, fullscreen_attachment, needs_srgb_encoding},
    texture::Texture,
};

pub(crate) use composition::DrawStreams;
use effects::{AliasState, BloomTarget};
use geometry::{GeometryPass, geometry_pipeline, terrain_pipeline};
use materials::Materials;
use radiance_3d::Radiance;
use resources::{Bindings, Environment, EnvironmentUpload, Inputs, VERTEX_OFFSET};
use shadows::Shadows;
use surface::SurfacePipelines;

struct Target {
    extent: vk::Extent2D,
    format: vk::SurfaceFormatKHR,
    hdr: Image,
    multisampled_hdr: Option<Image>,
    resolve: Pipeline,
    bloom: Option<BloomTarget>,
    ao_position: Option<Image>,
    ao_depth: Option<Image>,
    ao_bloom: AliasState,
    ao_depth_msaa: AliasState,
    surface_cached_for_ao: bool,
    overlays: RuntimeOverlays,
}

pub(crate) struct Lighting {
    target: Option<Target>,
    shadows: Shadows,
    shade_pipeline: Pipeline,
    terrain_pipelines: [[Option<Pipeline>; 2]; 2],
    radiance: Option<Radiance>,
    sky_pipeline: Option<Pipeline>,
    surface_pipelines: SurfacePipelines,
    world_guide_pipeline: Option<Pipeline>,
    particle_pipeline: Option<Pipeline>,
    sprite_pipelines: [Option<Pipeline>; HdrWorldSpriteMode::ALL.len()],
    materials: Option<Materials>,
    bindings: Bindings,
    inputs: Inputs,
    environment: Environment,
    environment_upload: Option<EnvironmentUpload>,
    environment_submitted: bool,
    gpu: Rc<Gpu>,
    anti_aliasing: AntiAliasing,
}

impl Lighting {
    pub fn new(gpu: Rc<Gpu>, anti_aliasing: AntiAliasing) -> Result<Self> {
        let (environment, upload) = EnvironmentUpload::new(gpu.clone())?;
        let inputs = Inputs::new(gpu.clone()).context("allocate Vulkan lighting inputs")?;
        let bindings = Bindings::new(gpu.clone(), &inputs, &environment)
            .context("allocate Vulkan lighting descriptor bindings")?;
        let shadows = Shadows::new(&gpu, &bindings)?;
        let shade_pipeline =
            geometry_pipeline(gpu.clone(), &bindings, GeometryPass::Shade, anti_aliasing)
                .context("create Vulkan HDR lighting pipeline")?;
        Ok(Self {
            target: None,
            shadows,
            shade_pipeline,
            terrain_pipelines: Default::default(),
            radiance: None,
            sky_pipeline: None,
            surface_pipelines: SurfacePipelines::default(),
            world_guide_pipeline: None,
            particle_pipeline: None,
            sprite_pipelines: Default::default(),
            materials: None,
            bindings,
            inputs,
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
        environment_view: Option<vk::ImageView>,
        textures: &TextureSlots<Texture>,
    ) -> Result<()> {
        self.shadows
            .prepare(&self.gpu, &mut self.bindings, &frame)?;
        self.bindings
            .set_environment(environment_view.unwrap_or(self.environment.map.view));
        self.bindings.material_decals.prepare(
            self.bindings.shade,
            extent,
            frame.material_decals,
            textures,
        )?;
        if frame.shows_sky() && self.sky_pipeline.is_none() {
            self.sky_pipeline = Some(
                Pipeline::without_depth_access(
                    self.gpu.clone(),
                    &[self.bindings.uniform_layout, self.bindings.shade_layout],
                    Graphics {
                        shader: include_bytes!(concat!(env!("OUT_DIR"), "/lighting.spv")),
                        vertex: c"vs_sky",
                        fragment: Some(c"fs_sky"),
                        input: vk::PipelineVertexInputStateCreateInfo::default(),
                        colors: &[HDR_FORMAT],
                        depth: true,
                        blend: Blend::Replace,
                        anti_aliasing: self.anti_aliasing,
                    },
                )
                .context("create Vulkan HDR sky pipeline")?,
            );
        }
        if self.target.is_none() {
            let hdr = Image::new(
                self.gpu.clone(),
                extent,
                HDR_FORMAT,
                vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
                subresource(vk::ImageAspectFlags::COLOR),
            )
            .context("create Vulkan HDR lighting target")?;
            let resolve = fullscreen_pipeline(
                self.gpu.clone(),
                &[self.bindings.uniform_layout, self.bindings.resolve_layout],
                format.format,
                c"fs_resolve",
            )
            .context("create Vulkan tone-map resolve pipeline")?;
            self.bindings.set_hdr(hdr.view);
            self.target = Some(Target {
                extent,
                format,
                hdr,
                multisampled_hdr: None,
                resolve,
                bloom: None,
                ao_position: None,
                ao_depth: None,
                ao_bloom: AliasState::Untried,
                ao_depth_msaa: AliasState::Untried,
                surface_cached_for_ao: false,
                overlays: RuntimeOverlays::default(),
            });
        }
        Ok(())
    }

    pub fn prepare_effects(&mut self, frame: LightingFrame<'_>, plan: &LightingPlan) -> Result<()> {
        if plan.uses_radiance_3d() {
            if self.radiance.is_none() {
                self.radiance = Some(Radiance::new(&self.gpu)?);
            }
            self.radiance
                .as_mut()
                .expect("allocated 3D radiance resources")
                .prepare(&self.gpu, &self.bindings, frame, self.anti_aliasing)?;
        }
        let screen_edges = plan.supports_screen_edges() && frame.uses_screen_edges();
        self.prepare_surface_pipelines(frame.uses_ao(), screen_edges)?;
        self.target
            .as_mut()
            .expect("lighting target was prepared")
            .prepare_effects(&self.gpu, &self.bindings, frame, plan, screen_edges)
    }

    pub fn prepare_terrain(
        &mut self,
        layout: vk::DescriptorSetLayout,
        ao: bool,
        radiance: bool,
    ) -> Result<()> {
        let variant = &mut self.terrain_pipelines[usize::from(ao)][usize::from(radiance)];
        if variant.is_none() {
            *variant = Some(
                terrain_pipeline(
                    self.gpu.clone(),
                    &self.bindings,
                    self.anti_aliasing,
                    ao,
                    radiance,
                    layout,
                )
                .context("create Vulkan HDR terrain pipeline")?,
            );
        }
        Ok(())
    }

    pub(crate) fn upload_inputs(
        &self,
        mut frame: LightingFrame<'_>,
        format: vk::SurfaceFormatKHR,
        inputs: LightingInputs,
    ) -> Result<()> {
        if !inputs.uploads_flat_vertices() {
            frame.vertices = &[];
        }
        if let Some(target) = &self.target {
            frame.uniforms.cull_lights_for_upload(zeph_rhi::Extent {
                width: target.extent.width,
                height: target.extent.height,
            });
        }
        self.inputs
            .write(frame, needs_srgb_encoding(format))
            .context("upload Vulkan lighting uniforms and geometry")
    }

    pub fn on_submit(&mut self, plan: &LightingPlan) {
        if plan.uses_radiance_3d() {
            self.radiance
                .as_mut()
                .expect("prepared 3D radiance")
                .on_submit();
        }
        self.environment_submitted = true;
        self.shadows.local_cache.commit();
    }

    pub fn retire_texture(
        &mut self,
        texture: TextureHandle,
        array_view: Option<vk::ImageView>,
    ) -> Result<()> {
        self.bindings
            .material_decals
            .retire_texture(self.bindings.shade, texture)?;
        self.shadows.local_cache.retire_texture(texture);
        if array_view == Some(self.bindings.environment_view) {
            self.bindings.set_environment(self.environment.map.view);
        }
        if let Some(materials) = &mut self.materials {
            materials.remove(texture);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn cached_material_sets(&self) -> usize {
        self.materials.as_ref().map_or(0, Materials::cached_sets)
    }

    pub fn record(
        &self,
        cmd: vk::CommandBuffer,
        output: DrawTarget<'_>,
        frame: Frame<'_>,
        timer: PassTimer<'_>,
        streams: DrawStreams<'_>,
        fxaa: Option<&Fxaa>,
    ) {
        let device = &self.gpu.device;
        if let Some(upload) = &self.environment_upload {
            upload.record(device, cmd, &self.environment);
        }
        let lighting = frame.lighting.expect("lighting frame was selected");
        let sky = lighting.shows_sky().then(|| {
            self.sky_pipeline
                .as_ref()
                .expect("sky pipeline was prepared")
        });
        let vertices = lighting.vertices.len() as u32;
        let target = self.target.as_ref().expect("lighting target was prepared");
        let bloom = lighting
            .uses_bloom()
            .then(|| target.bloom.as_ref().expect("bloom target was prepared"));
        let ao = lighting.uses_ao();
        let screen_edges = streams.plan.supports_screen_edges() && lighting.uses_screen_edges();
        let surface = (ao || screen_edges).then(|| {
            target
                .ao_position
                .as_ref()
                .expect("surface positions were prepared")
        });
        let materials = streams.material_streams.map(|buffers| {
            (
                self.materials
                    .as_ref()
                    .expect("HDR material resources were prepared"),
                buffers,
            )
        });
        let radiance = streams
            .plan
            .uses_radiance_3d()
            .then(|| self.radiance.as_ref().expect("prepared 3D radiance"));
        let radiance_shade = radiance.map(|lighting| lighting.shade(ao));
        let radiance_materials = radiance_shade
            .zip(lighting.radiance_3d)
            .filter(|(_, plan)| plan.material_vertex_count() != 0)
            .map(|((_, buffer), plan)| materials::RadianceStream {
                buffer,
                offset: plan.material_vertex_offset(),
                vertex_count: plan.material_vertex_count(),
            });
        for (stage, planned) in streams.plan.steps() {
            if stage == LightingStage::Present {
                output.record_overlay(device, cmd);
            }
            let mut barriers = [vk::ImageMemoryBarrier2::default(); 7];
            let mut count = 0;
            for transition in planned {
                if matches!(
                    transition.after,
                    Usage::Upload | Usage::Vertex | Usage::Uniform | Usage::TransferDestination
                ) {
                    continue;
                }
                let resource = streams
                    .plan
                    .resource(transition.resource)
                    .expect("lighting graph image has a Vulkan binding");
                if resource == LightingResource::RadianceVertices {
                    continue;
                }
                barriers[count] = match resource {
                    LightingResource::FxaaSource => fxaa
                        .expect("prepared HDR FXAA source")
                        .transition(transition),
                    LightingResource::Weighted(kind) => streams
                        .oit
                        .expect("prepared weighted HDR targets")
                        .transition(kind, transition),
                    _ => self.barrier(transition, resource, output, target, &lighting),
                };
                count += 1;
            }
            if surface.is_some() {
                use vk::PipelineStageFlags2 as Stage;
                let alias_source = match stage {
                    LightingStage::Shade
                        if streams.plan.resolves_msaa()
                            && target.ao_depth_msaa == AliasState::Shared =>
                    {
                        Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS
                    }
                    LightingStage::Bloom if target.ao_bloom == AliasState::Shared => {
                        Stage::COLOR_ATTACHMENT_OUTPUT | Stage::FRAGMENT_SHADER
                    }
                    _ => Stage::NONE,
                };
                if alias_source != Stage::NONE {
                    effects::synchronize_alias(device, cmd, alias_source);
                }
            }
            if count > 0 {
                let info = vk::DependencyInfo::default().image_memory_barriers(&barriers[..count]);
                unsafe { device.cmd_pipeline_barrier2(cmd, &info) };
            }
            let (index, pipeline, extent, color, depth, sampled) = match stage {
                LightingStage::Upload => continue,
                LightingStage::Cull => unreachable!("Vulkan uses CPU visibility"),
                LightingStage::RayShadowMask => unreachable!("native Vulkan has no ray mask"),
                LightingStage::Radiance3d => {
                    timer.start(1);
                    radiance.expect("prepared 3D radiance").record(device, cmd);
                    continue;
                }
                LightingStage::Shadow | LightingStage::LocalShadow => {
                    self.record_shadow(
                        cmd,
                        timer,
                        &lighting,
                        materials,
                        &streams,
                        stage == LightingStage::LocalShadow,
                    );
                    continue;
                }
                LightingStage::Surface => {
                    let surface = surface.expect("surface graph requires a position target");
                    (
                        // Keep the query range contiguous when bloom is disabled.
                        3 + u32::from(bloom.is_some()),
                        self.surface_pipelines
                            .surface
                            .as_ref()
                            .expect("surface pipeline was prepared"),
                        output.extent,
                        Some(multisample::color_attachment(surface.view, None, [0.0; 4])),
                        Some(multisample::depth_attachment(
                            target
                                .ao_depth
                                .as_ref()
                                .expect("surface depth was prepared")
                                .view,
                            vk::AttachmentStoreOp::DONT_CARE,
                        )),
                        None,
                    )
                }
                LightingStage::Shade => (
                    1,
                    radiance_shade.map_or_else(
                        || {
                            if ao {
                                self.surface_pipelines
                                    .shade_ao
                                    .as_ref()
                                    .expect("SSAO lighting pipeline was prepared")
                            } else {
                                &self.shade_pipeline
                            }
                        },
                        |(pipeline, _)| pipeline,
                    ),
                    output.extent,
                    Some(if let Some(oit) = streams.oit {
                        oit.opaque_attachment(lighting.shade_clear(frame.clear))
                    } else {
                        multisample::color_attachment(
                            target.hdr.view,
                            streams.plan.resolves_msaa().then(|| {
                                target
                                    .multisampled_hdr
                                    .as_ref()
                                    .expect("prepared multisample HDR color")
                            }),
                            lighting.shade_clear(frame.clear),
                        )
                    }),
                    Some(multisample::depth_attachment(
                        output.raster.depth.view,
                        if streams.oit.is_some() || output.samples_depth() {
                            vk::AttachmentStoreOp::STORE
                        } else {
                            vk::AttachmentStoreOp::DONT_CARE
                        },
                    )),
                    Some(self.bindings.shade),
                ),
                LightingStage::WeightedAccumulation => {
                    let oit = streams.oit.expect("prepared weighted HDR targets");
                    let indexed = streams
                        .indexed
                        .expect("weighted HDR requires indexed geometry");
                    let sets = [
                        self.bindings.uniform,
                        self.bindings.shade,
                        self.bindings.surface,
                    ];
                    let count = 2 + usize::from(ao);
                    oit.accumulate(device, cmd, &output.raster.depth, || {
                        self.record_indexed_blend(
                            cmd,
                            GeometryPass::shade(ao),
                            &sets[..count],
                            indexed,
                            true,
                        );
                    });
                    continue;
                }
                LightingStage::WeightedResolve => {
                    streams.oit.expect("prepared weighted HDR targets").resolve(
                        device,
                        cmd,
                        target.hdr.view,
                    );
                    timer.end(1);
                    continue;
                }
                LightingStage::Bloom => {
                    let bloom = bloom.expect("bloom graph requires a filter target");
                    (
                        3,
                        &bloom.filter,
                        bloom.extent,
                        Some(fullscreen_attachment(bloom.image.view)),
                        None,
                        Some(self.bindings.resolve),
                    )
                }
                LightingStage::ToneMap => (
                    2,
                    bloom.map_or(&target.resolve, |bloom| &bloom.resolve),
                    output.extent,
                    Some(fullscreen_attachment(
                        fxaa.map_or(output.color_view, |fxaa| fxaa.image.view),
                    )),
                    None,
                    Some(self.bindings.resolve),
                ),
                LightingStage::Fxaa => {
                    fxaa.expect("prepared HDR FXAA filter").record(
                        device,
                        cmd,
                        output.color_view,
                        true,
                        || {
                            if output.ascii.is_none() {
                                self.record_overlays(
                                    cmd,
                                    frame.hdr_composition_draws(),
                                    &streams,
                                    None,
                                );
                            }
                        },
                    );
                    timer.end(2);
                    continue;
                }
                LightingStage::Present => continue,
                LightingStage::Ascii => {
                    output
                        .ascii
                        .expect("prepared ASCII output")
                        .record(device, cmd);
                    timer.end_ascii();
                    continue;
                }
                LightingStage::AsciiOverlay => {
                    self.record_overlays(
                        cmd,
                        frame.hdr_composition_draws(),
                        &streams,
                        output.ascii,
                    );
                    continue;
                }
                LightingStage::Readback => {
                    output.copy_to_host(device, cmd);
                    continue;
                }
                LightingStage::TemporalResolve
                | LightingStage::TemporalCompose
                | LightingStage::TemporalDepthCopy
                | LightingStage::TemporalLayers
                | LightingStage::MotionReproject
                | LightingStage::MotionDisplay => {
                    unreachable!("Vulkan uses the non-temporal lighting graph")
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
            let extra_sampled = match stage {
                LightingStage::Shade if ao => Some(self.bindings.surface),
                LightingStage::ToneMap if bloom.is_some() => Some(self.bindings.bloom),
                _ => None,
            };
            let sets = [
                self.bindings.uniform,
                sampled.unwrap_or_default(),
                extra_sampled.unwrap_or_default(),
            ];
            let set_count =
                1 + usize::from(sampled.is_some()) + usize::from(extra_sampled.is_some());
            let fullscreen = matches!(stage, LightingStage::Bloom | LightingStage::ToneMap);
            let shade = GeometryPass::shade(ao);
            if stage != LightingStage::Shade || radiance.is_none() {
                timer.start(index);
            }
            unsafe {
                device.cmd_begin_rendering(cmd, &info);
                device.cmd_set_viewport(cmd, 0, &[viewport]);
                device.cmd_set_scissor(cmd, 0, &[area]);
                if stage == LightingStage::Shade
                    && let Some(sky) = sky
                {
                    device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, sky.handle);
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        sky.layout,
                        0,
                        &sets[..2],
                        &[],
                    );
                    device.cmd_draw(cmd, 3, 1, 0, 0);
                }
                if fullscreen || vertices > 0 {
                    let bind = |pipeline: &Pipeline| {
                        device.cmd_bind_pipeline(
                            cmd,
                            vk::PipelineBindPoint::GRAPHICS,
                            pipeline.handle,
                        );
                        device.cmd_bind_descriptor_sets(
                            cmd,
                            vk::PipelineBindPoint::GRAPHICS,
                            pipeline.layout,
                            0,
                            &sets[..set_count],
                            &[],
                        );
                    };
                    if !fullscreen {
                        let extra = radiance_shade
                            .filter(|_| stage == LightingStage::Shade)
                            .map(|(_, buffer)| buffer);
                        let buffers = [self.inputs.buffer.handle(), extra.unwrap_or_default()];
                        let count = 1 + usize::from(extra.is_some());
                        device.cmd_bind_vertex_buffers(
                            cmd,
                            0,
                            &buffers[..count],
                            &[VERTEX_OFFSET, 0][..count],
                        );
                    }
                    let mut first_vertex = 0;
                    if stage == LightingStage::Shade
                        && let Some((paint, terrain)) = frame.terrain.zip(streams.terrain)
                    {
                        let pipeline = self.terrain_pipelines[usize::from(ao)]
                            [usize::from(radiance_shade.is_some())]
                        .as_ref()
                        .expect("terrain pipeline was prepared");
                        bind(pipeline);
                        device.cmd_bind_descriptor_sets(
                            cmd,
                            vk::PipelineBindPoint::GRAPHICS,
                            pipeline.layout,
                            3,
                            &[terrain],
                            &[],
                        );
                        device.cmd_draw(cmd, paint.vertices, 1, 0, 0);
                        first_vertex = paint.vertices;
                    }
                    let count = if fullscreen {
                        3
                    } else {
                        vertices - first_vertex
                    };
                    if count > 0 {
                        bind(pipeline);
                        device.cmd_draw(cmd, count, 1, first_vertex, 0);
                    }
                }
                let pass = match stage {
                    LightingStage::Surface => Some(GeometryPass::Surface),
                    LightingStage::Shade => Some(shade),
                    _ => None,
                };
                if let Some(pass) = pass {
                    if let Some((materials, buffers)) = materials {
                        let stream = radiance_materials.filter(|_| pass.is_shade());
                        materials.record_batch(
                            cmd,
                            pass,
                            &sets[..set_count],
                            (buffers, stream),
                            false,
                            0,
                        );
                    }
                    self.record_indexed(cmd, pass, &sets[..set_count], &streams, 0);
                }
                if stage == LightingStage::Shade {
                    if screen_edges {
                        self.record_screen_edges(cmd);
                    }
                    self.record_opaque_sprites(cmd, frame.hdr_composition_draws(), &streams);
                    self.record_world_guides(cmd, frame.draws, &streams);
                    if streams.indexed.is_some() {
                        self.record_blend_sprites(cmd, frame.hdr_composition_draws(), &streams);
                    }
                    if streams.oit.is_none() {
                        self.record_blended(cmd, shade, frame.draws, &sets[..set_count], &streams);
                    }
                }
                if stage == LightingStage::ToneMap && fxaa.is_none() && output.ascii.is_none() {
                    self.record_overlays(cmd, frame.hdr_composition_draws(), &streams, None);
                }
                device.cmd_end_rendering(cmd);
            }
            if !(stage == LightingStage::ToneMap && fxaa.is_some()
                || stage == LightingStage::Shade && streams.oit.is_some())
            {
                timer.end(index);
            }
        }
    }

    fn barrier(
        &self,
        transition: &Transition,
        resource: LightingResource,
        output: DrawTarget<'_>,
        target: &Target,
        frame: &LightingFrame<'_>,
    ) -> vk::ImageMemoryBarrier2<'static> {
        use vk::{
            AccessFlags2 as Access, ImageAspectFlags as Aspect, PipelineStageFlags2 as Stage,
        };

        let (image, aspect) = match resource {
            LightingResource::Shadow => {
                (self.shadows.directional(frame).image.handle, Aspect::DEPTH)
            }
            LightingResource::LocalShadow => (self.shadows.local().image.handle, Aspect::DEPTH),
            LightingResource::RayShadowMask => unreachable!("native Vulkan has no ray mask"),
            LightingResource::RadianceVertices => unreachable!("3D radiance uses buffer barriers"),
            LightingResource::Hdr => (target.hdr.handle, Aspect::COLOR),
            LightingResource::MultisampledHdr => {
                return multisample::color_barrier(
                    target
                        .multisampled_hdr
                        .as_ref()
                        .expect("prepared multisample HDR color"),
                );
            }
            LightingResource::Bloom => (
                target
                    .bloom
                    .as_ref()
                    .expect("bloom graph requires a filter target")
                    .image
                    .handle,
                Aspect::COLOR,
            ),
            LightingResource::Depth => return output.depth_transition(transition),
            LightingResource::SurfacePosition => (
                target
                    .ao_position
                    .as_ref()
                    .expect("surface graph requires a position target")
                    .handle,
                Aspect::COLOR,
            ),
            LightingResource::SurfaceDepth => (
                target
                    .ao_depth
                    .as_ref()
                    .expect("surface graph requires a depth target")
                    .handle,
                Aspect::DEPTH,
            ),
            LightingResource::Environment => (self.environment.map.handle, Aspect::COLOR),
            LightingResource::Output => return output.image_transition(transition),
            LightingResource::Readback => unreachable!("buffer transition handled by readback"),
            LightingResource::FxaaSource => unreachable!("FXAA source uses its own transition"),
            LightingResource::AsciiCells => return output.ascii_transition(transition),
            LightingResource::Weighted(_) => {
                unreachable!("weighted images use their own transitions")
            }
            LightingResource::TemporalPreviousColor
            | LightingResource::TemporalPreviousDepth
            | LightingResource::IndexedMotion
            | LightingResource::MotionVectors
            | LightingResource::TemporalCompositionDepth
            | LightingResource::TemporalColor => {
                unreachable!("Vulkan uses the non-temporal lighting graph")
            }
        };
        let (old_layout, mut src_stage, mut src_access) = image_scope(transition.before);
        let (layout, dst_stage, dst_access) = image_scope(Some(transition.after));
        if transition.before.is_none() {
            // These allocations survive the discard at the start of the next lighting frame.
            if matches!(
                resource,
                LightingResource::Shadow
                    | LightingResource::LocalShadow
                    | LightingResource::SurfaceDepth
            ) {
                src_stage |= Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS;
                src_access |= Access::DEPTH_STENCIL_ATTACHMENT_WRITE;
            }
            if matches!(
                resource,
                LightingResource::Hdr | LightingResource::Bloom | LightingResource::SurfacePosition
            ) {
                src_stage |= Stage::COLOR_ATTACHMENT_OUTPUT;
                src_access |= Access::COLOR_ATTACHMENT_WRITE;
            }
            if matches!(
                resource,
                LightingResource::Shadow
                    | LightingResource::LocalShadow
                    | LightingResource::Hdr
                    | LightingResource::Bloom
                    | LightingResource::SurfacePosition
            ) {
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

fn fullscreen_pipeline(
    gpu: Rc<Gpu>,
    layouts: &[vk::DescriptorSetLayout],
    format: vk::Format,
    fragment: &CStr,
) -> Result<Pipeline> {
    Pipeline::new(
        gpu,
        layouts,
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/tonemap.spv")),
            vertex: c"vs_resolve",
            fragment: Some(fragment),
            input: vk::PipelineVertexInputStateCreateInfo::default(),
            colors: &[format],
            depth: false,
            blend: Blend::Replace,
            anti_aliasing: AntiAliasing::Off,
        },
    )
}
