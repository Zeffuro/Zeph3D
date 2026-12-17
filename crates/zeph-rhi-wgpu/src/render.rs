use std::{
    cell::RefCell,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, bail, ensure};
use zeph_rhi::{
    AlphaMode, AntiAliasing, Extent, Frame, FrameOutput, HdrWorldSpriteMode, IndexedFrameInputs,
    IndexedTransparency, LocalShadowUpdate, MAX_FRAME_VERTICES, MaterialDetailVertex,
    MaterialUvVertex, Options, RasterAa, RasterStage, TextureFormat, TextureHandle, TextureUpload,
    Vertex, VertexStream, VertexStreams, graph::CompiledGraph, lighting_motion_plan,
    lighting_plan_with_opaque_ao_depth, lighting_plan_with_visibility, premultiplied_viewport_plan,
    raster_plan_with_visibility,
};

use crate::{
    ascii::AsciiResolve,
    attachments::{self, DEPTH_FORMAT, HDR_FORMAT},
    fxaa::{Fxaa, hdr_encodes_srgb},
    gpu_errors,
    lighting::{
        DrawGeometry, FrameGeometry, HdrTemporalPass, Lighting, LightingOutput,
        supports_local_depth_copy,
    },
    texture::{self, Textures},
    timing::Timing,
    viewport::premultiply,
    visibility::{self, IndexedShadeSubmission, IndexedShadowWork, Visibility, VisibilityRaster},
    weighted::{self, WeightedPasses},
};

mod ao_depth;
mod handoff;
mod hdr_velocity;
mod indexed_hdr_motion;
mod local_shadows;
mod pipelines;
mod project_surface;
mod radiance_2d;
pub(crate) mod radiance_3d;
mod raster;
mod temporal_instances;
pub(super) use pipelines::{
    MATERIAL_VERTEX_BUFFERS, Pipelines, VERTEX_ATTRIBUTES, coverage_color_writes, vertex_layout,
};
pub(super) use raster::MaterialMaps;
pub(crate) use temporal_instances::temporal_pose_capacity;

#[derive(Clone, Copy)]
pub(super) struct FrameTarget<'a> {
    pub color: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    pub destination: FrameOutput,
    pub ascii: Option<AsciiResolve<'a>>,
}

#[derive(Default)]
struct LightingPreparation {
    composition_depth: bool,
    opaque_ao_depth: bool,
    screen_edges: bool,
}

impl<'a> FrameTarget<'a> {
    pub fn new(
        color: &'a wgpu::TextureView,
        depth: &'a wgpu::TextureView,
        destination: FrameOutput,
    ) -> Self {
        Self {
            color,
            depth,
            destination,
            ascii: None,
        }
    }
}

#[derive(Default)]
pub(super) struct NativeUpscalers {
    #[cfg(windows)]
    pub(super) streamline: std::cell::RefCell<Option<crate::dlss::Streamline>>,
    #[cfg(windows)]
    pub(super) vulkan_dlss: std::cell::RefCell<Option<crate::dlss::vulkan::Upscaler>>,
    #[cfg(windows)]
    pub(super) dx12_upscaler: std::cell::RefCell<Option<crate::dx12_upscale::Dx12Upscaler>>,
}

pub(super) struct RenderDevice<N = NativeUpscalers> {
    pub(super) native: N,
    pub(super) adapter: wgpu::Adapter,
    pub(super) adapter_name: String,
    pub(super) driver_info: Option<String>,
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) timing: Option<Timing>,
    device_lost: Option<Arc<OnceLock<String>>>,
    pipelines: Pipelines,
    project_surfaces: project_surface::Pipelines,
    pub(super) color_format: wgpu::TextureFormat,
    pub(super) requested_aa: AntiAliasing,
    pub(super) anti_aliasing: AntiAliasing,
    multisampled_color: Option<(Extent, wgpu::TextureView)>,
    fxaa: Option<Fxaa>,
    weighted_support: [bool; 2],
    weighted_temporal_ldr_supported: bool,
    weighted: WeightedPasses,
    lighting: [Option<Lighting>; 2],
    pub(super) terrain: Option<crate::terrain::TerrainBindings>,
    radiance_2d: Option<radiance_2d::Radiance2d>,
    radiance_3d: RefCell<Option<radiance_3d::ShadeCache>>,
    local_depth_copy_supported: bool,
    ray_shadows: bool,
    pub(super) visibility: Visibility,
    visibility_capacity: usize,
    pub(super) textures: Textures,
    vertices: wgpu::Buffer,
    detail_vertices: Option<wgpu::Buffer>,
    material_uvs: Option<wgpu::Buffer>,
}

impl RenderDevice {
    pub(super) fn new(
        adapter: wgpu::Adapter,
        color_format: wgpu::TextureFormat,
        options: Options,
        interval_timing: bool,
    ) -> Result<Self> {
        Self::new_observed(adapter, color_format, options, interval_timing, |_| {})
    }

    pub(super) fn new_observed(
        adapter: wgpu::Adapter,
        color_format: wgpu::TextureFormat,
        options: Options,
        interval_timing: bool,
        device_created: impl FnOnce(&wgpu::Device),
    ) -> Result<Self> {
        Self::open(
            adapter,
            color_format,
            options,
            interval_timing,
            false,
            device_created,
        )
    }

    pub(super) fn new_with_ray_shadows(
        adapter: wgpu::Adapter,
        color_format: wgpu::TextureFormat,
        options: Options,
    ) -> Result<Self> {
        Self::open(adapter, color_format, options, false, true, |_| {})
    }

    fn open(
        adapter: wgpu::Adapter,
        color_format: wgpu::TextureFormat,
        options: Options,
        interval_timing: bool,
        ray_shadows: bool,
        device_created: impl FnOnce(&wgpu::Device),
    ) -> Result<Self> {
        let info = adapter.get_info();
        let adapter_name = format!("{} ({})", info.name, info.backend.to_str());
        let available_features = adapter.features();
        let mut required_features = available_features
            & (wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::INDIRECT_FIRST_INSTANCE);
        if visibility::counted::requested() {
            required_features |= available_features & wgpu::Features::MULTI_DRAW_INDIRECT_COUNT;
        }
        if options.gpu_timing {
            let mut feature = wgpu::Features::TIMESTAMP_QUERY;
            if interval_timing || options.anti_aliasing == AntiAliasing::Taa {
                feature |= wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
            }
            ensure!(
                available_features.contains(feature),
                "GPU timing requested, but {adapter_name} does not support wgpu timestamp queries"
            );
            required_features |=
                feature | (available_features & wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
            if cfg!(windows)
                && info.backend == wgpu::Backend::Vulkan
                && info.vendor == 0x1002
                && info.device_type == wgpu::DeviceType::IntegratedGpu
            {
                // The Radeon Vulkan transfer can read a partially updated timestamp resolve.
                required_features |= available_features & wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
            }
        }
        let mut limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        let candidate_storage = visibility::FUSED_TRANSLATION_STORAGE_BUFFERS;
        if adapter.limits().max_storage_buffers_per_shader_stage >= candidate_storage {
            limits.max_storage_buffers_per_shader_stage = limits
                .max_storage_buffers_per_shader_stage
                .max(candidate_storage);
        }
        let experimental = if ray_shadows {
            let feature = wgpu::Features::EXPERIMENTAL_RAY_QUERY;
            ensure!(
                available_features.contains(feature),
                "{adapter_name} does not support ray queries"
            );
            required_features |= feature;
            limits = limits.using_minimum_supported_acceleration_structure_values();
            unsafe { wgpu::ExperimentalFeatures::enabled() }
        } else {
            wgpu::ExperimentalFeatures::disabled()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Zeph3D wgpu device"),
            required_features,
            required_limits: limits,
            experimental_features: experimental,
            ..Default::default()
        }))
        .with_context(|| format!("requesting wgpu device for {adapter_name}"))?;
        device_created(&device);

        let device_lost = Arc::new(OnceLock::new());
        let lost = device_lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            let _ = lost.set(format!("{reason:?}: {message}"));
        });
        Self::from_device(
            adapter,
            device,
            queue,
            color_format,
            options,
            Some(device_lost),
            ray_shadows,
        )
    }

    pub(super) fn with_shared_device(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        requested_aa: AntiAliasing,
    ) -> Result<Self> {
        Self::from_device(
            adapter.clone(),
            device.clone(),
            queue.clone(),
            color_format,
            Options {
                anti_aliasing: requested_aa,
                ..Default::default()
            },
            None,
            false,
        )
    }

    fn from_device(
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        color_format: wgpu::TextureFormat,
        options: Options,
        device_lost: Option<Arc<OnceLock<String>>>,
        ray_shadows: bool,
    ) -> Result<Self> {
        let info = adapter.get_info();
        let adapter_name = format!("{} ({})", info.name, info.backend.to_str());
        let driver = format!("{} {}", info.driver, info.driver_info);
        let driver = driver.trim();
        let driver_info = (!driver.is_empty()).then(|| driver.to_owned());
        let requested_aa = options.anti_aliasing;
        let anti_aliasing = attachments::negotiate(requested_aa, &adapter, &device, color_format);
        let samples = attachments::sample_count(anti_aliasing);
        let (textures, pipelines, vertices, timing) =
            gpu_errors(&device, "creating wgpu render resources", || {
                let textures = Textures::new(&adapter, &device);
                let pipelines = Pipelines::new(&device, color_format, textures.layout(), samples);
                let vertices = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Showcase vertices"),
                    size: (MAX_FRAME_VERTICES * size_of::<Vertex>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let timing = options
                    .gpu_timing
                    .then(|| Timing::new(&device, &queue))
                    .transpose();
                (textures, pipelines, vertices, timing)
            })?;

        let visibility_capacity = visibility::capacity(&adapter, &device);
        let local_depth_copy_supported = supports_local_depth_copy(&adapter, &device);
        let weighted_support = [color_format, HDR_FORMAT]
            .map(|format| weighted::supported(&adapter, &device, format, samples));
        let weighted_temporal_ldr_supported = if samples == 1 {
            weighted_support[0]
        } else {
            weighted::supported(&adapter, &device, color_format, 1)
        };
        Ok(Self {
            native: NativeUpscalers::default(),
            adapter,
            adapter_name,
            driver_info,
            device,
            queue,
            timing: timing?,
            device_lost,
            pipelines,
            project_surfaces: Default::default(),
            color_format,
            requested_aa,
            anti_aliasing,
            multisampled_color: None,
            fxaa: None,
            weighted_support,
            weighted_temporal_ldr_supported,
            weighted: WeightedPasses::default(),
            lighting: [None, None],
            terrain: None,
            radiance_2d: None,
            radiance_3d: RefCell::default(),
            local_depth_copy_supported,
            ray_shadows,
            visibility: Visibility::new(ray_shadows, info.backend),
            visibility_capacity,
            textures,
            vertices,
            detail_vertices: None,
            material_uvs: None,
        })
    }

    pub(super) fn check_extent(&self, extent: Extent, target: &str) -> Result<()> {
        let Extent { width, height } = extent;
        let limit = self.device.limits().max_texture_dimension_2d;
        ensure!(
            width <= limit && height <= limit,
            "wgpu {target} extent {width}x{height} exceeds the device limit of {limit}"
        );
        Ok(())
    }

    pub(super) fn create_depth(&self, extent: Extent) -> wgpu::TextureView {
        self.create_depth_target(extent, false)
    }

    pub(super) fn create_depth_target(&self, extent: Extent, sampled: bool) -> wgpu::TextureView {
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if sampled {
            usage |= wgpu::TextureUsages::TEXTURE_BINDING;
        }
        attachments::attachment(
            &self.device,
            "Showcase depth",
            extent,
            DEPTH_FORMAT,
            attachments::sample_count(self.anti_aliasing),
            usage,
        )
    }

    pub(super) fn rebuild_pipelines(&mut self, format: wgpu::TextureFormat) -> Result<()> {
        let anti_aliasing =
            attachments::negotiate(self.requested_aa, &self.adapter, &self.device, format);
        self.pipelines = gpu_errors(&self.device, "rebuilding wgpu render pipelines", || {
            Pipelines::new(
                &self.device,
                format,
                self.textures.layout(),
                attachments::sample_count(anti_aliasing),
            )
        })?;
        self.color_format = format;
        self.anti_aliasing = anti_aliasing;
        self.multisampled_color = None;
        self.fxaa = None;
        let samples = attachments::sample_count(anti_aliasing);
        self.weighted_support = [format, HDR_FORMAT]
            .map(|format| weighted::supported(&self.adapter, &self.device, format, samples));
        self.weighted_temporal_ldr_supported = if samples == 1 {
            self.weighted_support[0]
        } else {
            weighted::supported(&self.adapter, &self.device, format, 1)
        };
        self.weighted = WeightedPasses::default();
        self.lighting = [None, None];
        self.radiance_2d = None;
        Ok(())
    }

    fn prepare_lighting(
        &mut self,
        extent: Extent,
        frame: Frame<'_>,
        mode: IndexedTransparency,
        samples: u32,
        effects: LightingPreparation,
    ) -> Result<()> {
        let scene = frame.lighting.context("missing wgpu lighting frame")?;
        let slot = usize::from(samples > 1);
        let has_materials = !frame.material_details.is_empty();
        let indexed = frame.visibility.is_some();
        let gpu = self.uses_visibility_compute(frame);
        if has_materials {
            self.prepare_material_buffers(frame)?;
        }
        let bloom_source = extent;
        #[cfg(windows)]
        let bloom_source = self.upscale_output().unwrap_or(bloom_source);
        if let Some(inactive) = &mut self.lighting[1 - slot] {
            inactive.release_screen_edge_surface(false);
        }
        let lighting = self.lighting[slot]
            .as_mut()
            .expect("lighting resources were prepared");
        let sorted_samples = if self.weighted.targets().is_some() {
            1
        } else {
            samples
        };
        lighting.prepare_targets(&self.device, extent, sorted_samples)?;
        if scene.uses_cascaded_shadows() {
            lighting.prepare_shadow_atlas(&self.device)?;
        }
        if scene.uses_local_shadows() {
            lighting.prepare_local_shadow_bindings(&self.device, scene.uses_cascaded_shadows())?;
        }
        if let Some(handle) = scene.environment {
            lighting.prepare_environment(
                &self.device,
                &scene,
                handle,
                self.textures.environment_view(handle)?,
            )?;
            if scene.shows_sky() {
                lighting.prepare_sky(&self.device, samples, false)?;
            }
        }
        lighting.prepare_material_decals(&self.device, &self.queue, scene, &self.textures)?;
        if scene.uses_bloom() {
            lighting.prepare_bloom(&self.device, self.color_format, bloom_source)?;
        }
        let ao = scene.uses_ao();
        lighting.select_ao_input(frame, samples, effects.screen_edges);
        lighting.prepare_surface_effects(
            &self.device,
            samples,
            ao,
            effects.opaque_ao_depth,
            effects.screen_edges,
        )?;
        let uses_surface = ao || effects.screen_edges;
        let radiance = scene.radiance_3d.filter(|_| frame.uses_3d_radiance());
        let mut indexed_radiance = None;
        if let Some(plan) = radiance {
            let cache = self.radiance_3d.get_mut();
            if cache.is_none() {
                *cache = Some(radiance_3d::ShadeCache::new(&self.device)?);
            }
            let cache = cache.as_mut().unwrap();
            cache.prepare(&self.device, &self.queue, plan)?;
            indexed_radiance = cache.indexed_output(plan);
        }
        if frame.terrain.is_some() {
            lighting.prepare_terrain_shade(
                &self.device,
                &self
                    .terrain
                    .as_ref()
                    .expect("prepared wgpu terrain bindings")
                    .layout,
                samples,
                scene.uses_ao(),
                radiance.is_some(),
            )?;
        }
        if has_materials || indexed {
            let coverage = samples == 4
                && frame
                    .draws
                    .iter()
                    .any(|draw| draw.alpha == AlphaMode::Coverage);
            let layout = self.textures.lighting_material_layout(&self.device)?;
            if let Some(batch) = frame.visibility {
                let camera = self.visibility.indexed_camera(frame, gpu);
                lighting.prepare_indexed(
                    &self.device,
                    layout,
                    frame,
                    (samples, coverage, uses_surface),
                    (
                        camera,
                        indexed_radiance,
                        self.visibility.material_packing(batch),
                        self.visibility.compact_shadows(batch),
                    ),
                    self.visibility.has_indexed_blends().then_some(mode),
                )?;
            } else {
                lighting.prepare_materials(
                    &self.device,
                    layout,
                    scene,
                    (samples, coverage, uses_surface),
                    radiance.is_some_and(|plan| plan.material_vertex_count() != 0),
                )?;
            }
            for bindings in texture::material_runs(frame.draws, true)
                .filter_map(|draw| draw.lighting_material_bindings())
            {
                self.textures
                    .prepare_lighting_material(&self.device, bindings)?;
            }
        }
        let composition_draws = frame.hdr_composition_draws();
        if scene.shows_overlay() || scene.shows_world_guides() {
            for draw in composition_draws {
                if let Some((texture, sampler)) = draw.custom_sprite_sampling()
                    && (draw.is_hdr_overlay() && scene.shows_overlay()
                        || draw.hdr_world_sprite().is_some() && scene.shows_world_guides())
                {
                    self.textures.prepare(&self.device, texture, sampler)?;
                }
            }
        }
        lighting.prepare_composition(
            &self.device,
            self.textures.layout(),
            scene,
            (self.color_format, samples),
            composition_draws,
            effects.composition_depth,
        )
    }

    pub(super) fn prepare_temporal_lighting(
        &mut self,
        extent: Extent,
        mut frame: Frame<'_>,
        visualize_motion: bool,
    ) -> Result<IndexedTransparency> {
        if let Some(paint) = frame.terrain {
            self.prepare_terrain(paint)?;
        }
        if visualize_motion && let Some(scene) = &mut frame.lighting {
            scene.radiance_3d = None;
        }
        let world_layers = !visualize_motion
            && frame
                .lighting
                .is_some_and(|lighting| lighting.shows_world_guides());
        let composition_draws = frame.hdr_composition_draws();
        let composition_depth = world_layers
            && composition_draws
                .iter()
                .any(|draw| draw.writes_hdr_composition_depth());
        let mode = if !composition_depth
            && frame
                .visibility
                .is_some_and(|batch| batch.transparency() == IndexedTransparency::Weighted)
            && !(world_layers
                && composition_draws
                    .iter()
                    .any(|draw| draw.hdr_world_sprite_mode() == Some(HdrWorldSpriteMode::Blend)))
            && weighted::supported(&self.adapter, &self.device, HDR_FORMAT, 1)
        {
            IndexedTransparency::Weighted
        } else {
            IndexedTransparency::Sorted
        };
        let local_shadow_update = self.prepare_local_shadow_atlas(extent, frame, 1)?;
        self.prepare_visibility(frame, mode, 1, !visualize_motion, local_shadow_update)?;
        self.weighted.prepare(
            &self.device,
            extent,
            HDR_FORMAT,
            1,
            mode == IndexedTransparency::Weighted && self.visibility.has_indexed_blends(),
        )?;
        self.prepare_lighting(
            extent,
            frame,
            mode,
            1,
            LightingPreparation {
                composition_depth,
                ..Default::default()
            },
        )?;
        if self.ray_shadows && !visualize_motion {
            self.lighting[0]
                .as_mut()
                .expect("prepared temporal lighting")
                .prepare_ray_shadows(
                    &self.device,
                    &self.queue,
                    frame,
                    self.visibility.ray_mesh(),
                )?;
        }
        Ok(mode)
    }

    pub(super) fn temporal_hdr_color(&self) -> &wgpu::TextureView {
        self.lighting[0]
            .as_ref()
            .expect("prepared temporal lighting")
            .hdr_color()
    }

    pub(super) fn encode_lighting(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: FrameTarget<'_>,
        frame: Frame<'_>,
        temporal: Option<&HdrTemporalPass<'_>>,
        shade_submission: Option<&mut Option<IndexedShadeSubmission>>,
    ) -> Result<Option<&'static CompiledGraph>> {
        self.write_terrain(frame);
        let multisampled = temporal.is_none() && self.anti_aliasing == AntiAliasing::Msaa4x;
        let lighting = self.lighting[usize::from(multisampled)]
            .as_ref()
            .context("missing wgpu lighting resources")?;
        let mut scene = frame.lighting.context("missing wgpu lighting frame")?;
        scene.uniforms.settings[3] = f32::from(u8::from(hdr_encodes_srgb(self.color_format)));
        let fxaa = self.fxaa.as_ref().filter(|_| temporal.is_none());
        let aa = if temporal.is_some() {
            RasterAa::Off
        } else {
            RasterAa::new(self.anti_aliasing)
        };
        let mut visibility = self.visibility_inputs(frame);
        let ray_shadows =
            temporal.is_some_and(|pass| !pass.visualize_motion) && lighting.ray_shadows_active();
        visibility.ray_shadows = ray_shadows;
        if ray_shadows {
            lighting.write_ray_shadows(&self.queue, scene);
            scene.uniforms.local_shadows.counts[3] = 1;
        }
        // Both depth and cascade previews can still sample a disabled atlas.
        let skip_directional =
            lighting.begin_directional_shadow(frame, target.destination, &self.visibility)
                || (!scene.needs_directional_shadow_depth()
                    && !matches!(scene.uniforms.settings[2], 1.0 | 11.0));
        let reuse_local_atlas = lighting.local_shadow_update() == LocalShadowUpdate::Reuse;
        if reuse_local_atlas {
            visibility.shadows.reuse_local_atlas();
        }
        if let Some(timing) = &self.timing {
            timing.set_shadow_reuse(skip_directional, reuse_local_atlas);
        }
        let plan = if let Some(pass) = temporal.filter(|pass| pass.visualize_motion) {
            lighting_motion_plan(frame, pass.inputs, visibility)
        } else if temporal.is_none()
            && aa == RasterAa::Off
            && scene.uses_ao()
            && lighting.uses_opaque_ao_depth()
        {
            lighting_plan_with_opaque_ao_depth(target.destination, frame, visibility)
        } else {
            lighting_plan_with_visibility(
                target.destination,
                frame,
                temporal.map(|pass| pass.inputs),
                visibility,
                aa,
            )
        };
        let inputs = plan.inputs();
        lighting.write(&self.queue, scene, inputs.uploads_flat_vertices());
        let streams = inputs.vertex_streams();
        let has_vertices = streams.contains(VertexStream::Vertices);
        let has_materials = streams.contains(VertexStream::MaterialDetails);
        if has_vertices {
            self.write_vertices(frame, streams);
        }
        let gpu = self.uses_visibility_compute(frame);
        let geometry = if frame.visibility.is_some() {
            Some(FrameGeometry::Indexed(self.visibility.indexed_geometry(
                frame,
                &self.textures,
                gpu,
            )))
        } else {
            has_vertices.then(|| {
                FrameGeometry::Stream(DrawGeometry {
                    vertices: &self.vertices,
                    material_buffers: has_materials
                        .then(|| [self.detail_buffer(), self.material_uv_buffer()]),
                    textures: &self.textures,
                })
            })
        };
        let mut radiance = self.radiance_3d.borrow_mut();
        if let Some(cache) = radiance.as_mut() {
            cache.discard_recording();
        }
        lighting.encode(
            encoder,
            LightingOutput {
                device: &self.device,
                output: target.color,
                depth: target.depth,
                ascii: target.ascii,
                sample_depth: target.destination.samples_ascii_depth(),
                weighted: self.weighted.targets(),
                fxaa,
                temporal,
                radiance: radiance.as_mut().filter(|_| plan.uses_radiance_3d()),
                cull: gpu.then_some(&self.visibility),
                ray_shadows,
                skip_directional,
                overlay: (has_vertices && scene.shows_overlay())
                    .then_some((&self.vertices, &self.textures)),
                indexed_sprites: (has_vertices
                    && frame.visibility.is_some()
                    && scene.shows_world_guides())
                .then_some((&self.vertices, &self.textures)),
                terrain: frame
                    .terrain
                    .map(|paint| (paint.vertices, self.terrain.as_ref().unwrap().group())),
                shade_submission,
            },
            frame,
            geometry,
            self.timing.as_ref(),
            plan,
        )
    }

    pub(super) fn check_device(&self) -> Result<()> {
        if let Some(reason) = self.device_lost.as_deref().and_then(OnceLock::get) {
            bail!("wgpu device lost: {reason}");
        }
        Ok(())
    }

    pub(super) fn ray_shadows_active(&self) -> bool {
        self.lighting[0]
            .as_ref()
            .is_some_and(Lighting::ray_shadows_active)
    }

    pub(super) fn supports_texture_format(&self, format: TextureFormat) -> bool {
        texture::supported(&self.adapter, &self.device, format)
    }

    pub(super) fn max_sampler_anisotropy(&self) -> u16 {
        self.textures.max_sampler_anisotropy()
    }

    pub(super) fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        Ok(self.upload_textures(&[upload])?.remove(0))
    }

    pub(super) fn upload_textures(
        &mut self,
        uploads: &[TextureUpload<'_>],
    ) -> Result<Vec<TextureHandle>> {
        zeph_profile::scope!("wgpu texture upload batch");
        self.check_device()?;
        for upload in uploads {
            ensure!(
                self.supports_texture_format(upload.format),
                "wgpu adapter {} cannot sample {:?} textures",
                self.adapter_name,
                upload.format
            );
        }
        self.textures.upload(&self.device, &self.queue, uploads)
    }

    pub(super) fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.textures.unload(texture)?;
        if let Some(terrain) = &mut self.terrain {
            terrain.retire_texture(texture);
        }
        for lighting in self.lighting.iter_mut().flatten() {
            lighting.forget_environment(texture);
            lighting.retire_material_decal_texture(texture);
            lighting.retire_local_shadow_texture(texture);
            lighting.invalidate_directional_shadow();
        }
        Ok(())
    }

    pub(super) fn prepare_terrain(&mut self, paint: zeph_rhi::TerrainPaint<'_>) -> Result<()> {
        if self.terrain.is_none() {
            self.terrain = Some(crate::terrain::TerrainBindings::new(&self.device)?);
        }
        self.terrain
            .as_mut()
            .unwrap()
            .prepare(&self.device, &self.textures, paint.textures)
    }

    pub(super) fn validate_frame(&self, frame: Frame<'_>) -> Result<()> {
        frame.validate()?;
        self.check_device()?;
        for texture in frame.texture_handles() {
            self.textures.get(texture)?;
        }
        if let Some(environment) = frame.lighting.and_then(|scene| scene.environment) {
            self.textures.environment_view(environment)?;
        }
        Ok(())
    }

    pub(super) fn prepare_offscreen(
        &mut self,
        extent: Extent,
        frame: Frame<'_>,
        destination: FrameOutput,
    ) -> Result<()> {
        zeph_profile::scope!("wgpu prepare offscreen frame");
        self.validate_frame(frame)?;
        self.prepare_passes(extent, frame, destination)
    }

    pub(super) fn prepare_passes(
        &mut self,
        extent: Extent,
        frame: Frame<'_>,
        destination: FrameOutput,
    ) -> Result<()> {
        if let Some(paint) = frame.terrain {
            self.prepare_terrain(paint)?;
        }
        if self.anti_aliasing == AntiAliasing::Fxaa {
            if self.fxaa.is_none() {
                self.fxaa = Some(Fxaa::new(&self.device, self.color_format)?);
            }
            self.fxaa.as_mut().unwrap().prepare(&self.device, extent)?;
        }
        let mode = self.indexed_transparency(frame);
        let samples = attachments::sample_count(self.anti_aliasing);
        let local_shadow_update = self.prepare_local_shadow_atlas(extent, frame, samples)?;
        self.prepare_visibility(frame, mode, samples, true, local_shadow_update)?;
        let hdr = frame.lighting.is_some();
        let weighted =
            mode == IndexedTransparency::Weighted && self.visibility.has_indexed_blends();
        self.weighted.prepare(
            &self.device,
            extent,
            if hdr { HDR_FORMAT } else { self.color_format },
            samples,
            weighted,
        )?;
        if weighted {
            self.multisampled_color = None;
        }
        if hdr {
            let opaque_ao_depth =
                ao_depth::eligible(frame, destination, self.anti_aliasing, weighted);
            let screen_edges = matches!(
                destination,
                FrameOutput::Color | FrameOutput::Surface | FrameOutput::Readback
            ) && frame
                .lighting
                .is_some_and(|scene| scene.uses_screen_edges());
            return self.prepare_lighting(
                extent,
                frame,
                mode,
                samples,
                LightingPreparation {
                    opaque_ao_depth,
                    screen_edges,
                    ..Default::default()
                },
            );
        }
        self.release_unused_hdr_depth();
        if weighted && let Some(lighting) = &mut self.lighting[usize::from(samples > 1)] {
            lighting.discard_multisampled_color();
        }
        if !frame.stream_draws().is_empty() {
            self.prepare_raster_draws(frame)?;
        }
        if let Some(lighting) = frame.radiance_2d {
            self.prepare_radiance_2d(extent, lighting, samples)?;
        }
        if !weighted
            && self.anti_aliasing == AntiAliasing::Msaa4x
            && self
                .multisampled_color
                .as_ref()
                .is_none_or(|(size, _)| *size != extent)
        {
            let view = gpu_errors(&self.device, "creating wgpu multisampled color", || {
                attachments::attachment(
                    &self.device,
                    "Showcase multisampled color",
                    extent,
                    self.color_format,
                    samples,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                )
            })?;
            self.multisampled_color = Some((extent, view));
        }
        Ok(())
    }

    pub(super) fn release_unused_hdr_depth(&mut self) {
        if let Some(lighting) = &mut self.lighting[0] {
            lighting.release_opaque_ao_depth();
        }
        for lighting in self.lighting.iter_mut().flatten() {
            lighting.release_screen_edge_surface(false);
        }
    }

    pub(super) fn prepare_material_buffers(&mut self, frame: Frame<'_>) -> Result<()> {
        if self.detail_vertices.is_none() && !frame.material_details.is_empty() {
            self.detail_vertices = Some(material_vertex_buffer::<MaterialDetailVertex>(
                &self.device,
                "Showcase detail vertices",
            )?);
        }
        if self.material_uvs.is_none() && !frame.material_uvs.is_empty() {
            self.material_uvs = Some(material_vertex_buffer::<MaterialUvVertex>(
                &self.device,
                "Showcase material UVs",
            )?);
        }
        Ok(())
    }

    pub(super) fn encode_target(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: FrameTarget<'_>,
        frame: Frame<'_>,
        premultiply: Option<&premultiply::Pass<'_>>,
        shade_submission: Option<&mut Option<IndexedShadeSubmission>>,
    ) -> Result<Option<&'static CompiledGraph>> {
        if frame.lighting.is_some() {
            debug_assert!(premultiply.is_none());
            return self.encode_lighting(encoder, target, frame, None, shade_submission);
        }
        Ok(Some(self.encode_raster(
            encoder,
            target,
            frame,
            premultiply,
        )))
    }

    pub(super) fn encode_raster(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: FrameTarget<'_>,
        frame: Frame<'_>,
        premultiply: Option<&premultiply::Pass<'_>>,
    ) -> &'static CompiledGraph {
        self.write_terrain(frame);
        let indexed = self.visibility_inputs(frame);
        let aa = RasterAa::new(self.anti_aliasing);
        let (plan, output) = if let Some(pass) = premultiply {
            debug_assert!(target.ascii.is_none());
            (
                premultiplied_viewport_plan(frame, indexed, aa),
                pass.render_input(),
            )
        } else {
            (
                raster_plan_with_visibility(frame, target.destination, indexed, aa),
                target.color,
            )
        };
        for (stage, _) in plan.steps() {
            match stage {
                RasterStage::Upload => self.write_vertices(frame, plan.streams()),
                RasterStage::Cull => self.encode_visibility(encoder, frame),
                RasterStage::Draw => {
                    if frame.radiance_2d.is_some() {
                        self.encode_radiance_2d(encoder);
                    }
                    self.encode_raster_draw(encoder, output, target.depth, frame, plan);
                }
                RasterStage::WeightedAccumulation => self.encode_weighted_accumulation(
                    encoder,
                    target.depth,
                    frame,
                    plan.ascii_depth().is_some(),
                ),
                RasterStage::WeightedResolve => {
                    self.encode_raster_weighted_resolve(encoder, output, frame)
                }
                RasterStage::Fxaa => self.encode_raster_fxaa(
                    encoder,
                    output,
                    frame,
                    plan.has_overlay() && target.ascii.is_none(),
                ),
                RasterStage::Overlay => {
                    self.encode_raster_overlays(encoder, output, target.depth, frame, plan)
                }
                RasterStage::Premultiply => premultiply
                    .expect("prepared viewport input")
                    .encode(encoder),
                RasterStage::Ascii => target
                    .ascii
                    .expect("prepared ASCII resolve")
                    .encode(encoder),
                RasterStage::AsciiOverlay => self.encode_ascii_raster_overlays(
                    encoder,
                    target.ascii.expect("prepared ASCII resolve"),
                    frame,
                ),
                RasterStage::Output => break,
            }
        }
        plan.graph()
    }

    pub(super) fn write_terrain(&self, frame: Frame<'_>) {
        if let Some(paint) = frame.terrain {
            self.terrain
                .as_ref()
                .expect("prepared wgpu terrain bindings")
                .write(&self.queue, paint);
        }
    }

    pub(super) fn write_vertices(&self, frame: Frame<'_>, streams: VertexStreams) {
        if streams.contains(VertexStream::Vertices) {
            self.queue
                .write_buffer(&self.vertices, 0, bytemuck::cast_slice(frame.vertices));
        }
        self.write_material_vertices(frame, streams);
    }

    pub(super) fn write_material_vertices(&self, frame: Frame<'_>, streams: VertexStreams) {
        if streams.contains(VertexStream::MaterialDetails) {
            self.queue.write_buffer(
                self.detail_buffer(),
                0,
                bytemuck::cast_slice(frame.material_details),
            );
        }
        if streams.contains(VertexStream::MaterialUvs) {
            self.queue.write_buffer(
                self.material_uv_buffer(),
                0,
                bytemuck::cast_slice(frame.material_uvs),
            );
        }
    }

    pub(crate) fn visibility_inputs(&self, frame: Frame<'_>) -> IndexedFrameInputs {
        if frame.visibility.is_some() {
            IndexedFrameInputs {
                weighted: self.weighted.targets().is_some(),
                ..self.visibility.frame_inputs()
            }
        } else {
            IndexedFrameInputs::default()
        }
    }

    pub(crate) fn weighted_targets(&self) -> Option<&weighted::Targets> {
        self.weighted.targets()
    }

    pub(super) fn uses_visibility_compute(&self, frame: Frame<'_>) -> bool {
        frame
            .visibility
            .is_some_and(|batch| self.visibility_compute_limit(batch, frame).is_none())
    }

    pub(super) fn visibility_capacity(&self) -> usize {
        self.visibility_capacity
    }

    pub(super) fn needs_expanded_cube(&self, frame: Frame<'_>) -> bool {
        frame.visibility.is_some_and(|batch| batch.mesh().is_none())
            && !self.uses_visibility_compute(frame)
    }

    pub(super) fn direct_visibility_index_count(&self, frame: Frame<'_>) -> Option<usize> {
        frame
            .visibility
            .filter(|_| !self.uses_visibility_compute(frame))
            .map(|batch| self.visibility.direct_index_count(batch, frame.draws))
    }

    pub(super) fn visibility_indirect_arguments(&self, frame: Frame<'_>) -> Option<&wgpu::Buffer> {
        self.uses_visibility_compute(frame)
            .then(|| self.visibility.indirect_arguments())
    }

    pub(super) fn indexed_shadow_work(&self, frame: Frame<'_>) -> Option<IndexedShadowWork> {
        (frame.visibility.is_some() && frame.lighting.is_some())
            .then(|| self.visibility.indexed_shadow_work(frame.draws))
    }

    pub(super) fn indexed_blend_work(
        &self,
        frame: Frame<'_>,
    ) -> Option<visibility::IndexedBlendWork> {
        self.indexed_blend_work_for_mode(frame, self.indexed_transparency(frame))
    }

    pub(super) fn indexed_blend_work_for_mode(
        &self,
        frame: Frame<'_>,
        mode: IndexedTransparency,
    ) -> Option<visibility::IndexedBlendWork> {
        frame.visibility.map(|_| {
            let mut work = self.visibility.indexed_blend_work(frame.draws);
            work.transparency = frame
                .draws
                .iter()
                .any(|draw| draw.alpha == AlphaMode::Blend)
                .then_some(mode);
            work.weighted_attachment_bytes =
                self.weighted.targets().map_or(0, |targets| targets.bytes());
            work
        })
    }

    fn indexed_transparency(&self, frame: Frame<'_>) -> IndexedTransparency {
        let supported = self.weighted_support[usize::from(frame.lighting.is_some())];
        if supported {
            frame.indexed_transparency()
        } else {
            IndexedTransparency::Sorted
        }
    }

    #[cfg(test)]
    pub(crate) fn disable_weighted_transparency(&mut self) {
        self.weighted_support = [false; 2];
        self.weighted_temporal_ldr_supported = false;
    }

    fn prepare_visibility(
        &mut self,
        frame: Frame<'_>,
        mode: IndexedTransparency,
        samples: u32,
        shadow_receiver: bool,
        local_shadow_update: LocalShadowUpdate,
    ) -> Result<()> {
        zeph_profile::scope!("wgpu prepare visibility");
        if frame.visibility.is_some() {
            let gpu = self.uses_visibility_compute(frame);
            self.visibility.prepare(
                &self.device,
                &self.queue,
                frame,
                VisibilityRaster {
                    target: (self.color_format, samples),
                    mode: Some(mode),
                    temporal: false,
                    // A covered MSAA sample can shade an extrapolated pixel-center position.
                    shadow_receiver: shadow_receiver && samples == 1,
                    local_shadow_update,
                },
                &mut self.textures,
                gpu,
            )?;
        } else {
            self.visibility.clear_affine_preparation();
        }
        Ok(())
    }

    pub(super) fn indexed_geometry(&self, frame: Frame<'_>) -> visibility::IndexedGeometry<'_> {
        self.visibility
            .indexed_geometry(frame, &self.textures, self.uses_visibility_compute(frame))
    }

    pub(super) fn encode_visibility(&self, encoder: &mut wgpu::CommandEncoder, frame: Frame<'_>) {
        zeph_profile::scope!("wgpu encode visibility compute");
        self.visibility.encode(encoder, frame, self.timing.as_ref());
    }

    pub(super) fn commit_frame(&self, frame: Frame<'_>, temporal: bool) {
        if frame.visibility.is_some() {
            self.visibility.commit_candidate_fill();
        }
        if let Some(lighting) = self.frame_lighting(frame, temporal) {
            lighting.commit_local_shadow_atlas();
            lighting.commit_directional_shadow();
        }
        if let Some(plan) = frame.lighting.and_then(|scene| scene.radiance_3d)
            && let Some(cache) = self.radiance_3d.borrow_mut().as_mut()
        {
            cache.mark_submitted(plan);
        }
    }

    pub(super) fn submit_target(
        &self,
        encoder: wgpu::CommandEncoder,
        frame: Frame<'_>,
        temporal: bool,
    ) -> Result<wgpu::SubmissionIndex> {
        let submit = || self.queue.submit([encoder.finish()]);
        let radiance_pending = frame
            .lighting
            .and_then(|scene| scene.radiance_3d)
            .is_some_and(|plan| {
                self.radiance_3d
                    .borrow()
                    .as_ref()
                    .is_some_and(|cache| cache.pending_for(plan))
            });
        let submission = if radiance_pending
            || self
                .frame_lighting(frame, temporal)
                .is_some_and(|lighting| {
                    lighting.has_pending_local_shadow_atlas()
                        || lighting.has_pending_directional_shadow()
                }) {
            gpu_errors(&self.device, "submitting wgpu HDR caches", submit)?
        } else {
            submit()
        };
        self.commit_frame(frame, temporal);
        Ok(submission)
    }

    fn frame_lighting(&self, frame: Frame<'_>, temporal: bool) -> Option<&Lighting> {
        frame.lighting?;
        let multisampled = !temporal && self.anti_aliasing == AntiAliasing::Msaa4x;
        self.lighting[usize::from(multisampled)].as_ref()
    }

    pub(super) fn detail_buffer(&self) -> &wgpu::Buffer {
        self.detail_vertices
            .as_ref()
            .expect("prepared wgpu material detail buffers")
    }

    pub(super) fn material_uv_buffer(&self) -> &wgpu::Buffer {
        self.material_uvs
            .as_ref()
            .expect("prepared wgpu material UV buffer")
    }
}

fn material_vertex_buffer<T>(device: &wgpu::Device, label: &str) -> Result<wgpu::Buffer> {
    gpu_errors(device, "creating wgpu material auxiliary vertices", || {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (MAX_FRAME_VERTICES * size_of::<T>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    })
}
