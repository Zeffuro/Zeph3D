#[cfg(test)]
mod ascii_test;
mod basic;
mod project_surface;

use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Frame, IndexedFrameInputs, IndexedTransparency, LIGHTING_PASSES,
    LocalShadowUpdate, MAX_FRAME_VERTICES, RasterAa, TextureHandle, TextureSlots, Usage, Vertex,
    VertexStream, VertexStreams, lighting_plan_with_visibility, raster_plan_with_visibility,
};

use crate::{
    buffer::HostBuffer,
    context::{Gpu, submission_retired},
    draw_descriptors::DrawDescriptors,
    fxaa::Fxaa,
    lighting::{DrawStreams, Lighting},
    oit::OitCache,
    pipeline::Blend,
    presentation::subresource,
    radiance_2d::Radiance2d,
    screen_overlay::AsciiOverlay,
    target::{Destination, DrawTarget},
    terrain::TerrainBindings,
    texture::{Texture, TextureBindings},
    visibility::IndexedVisibility,
    wsi::WsiSubmission,
};

enum Submission {
    Idle,
    Pending,
    Indeterminate,
}

const TIMESTAMP_COUNT: u32 = (LIGHTING_PASSES * 2) as u32;
pub(crate) const LOCAL_SHADOW_PASS: u32 = 5;

#[derive(Clone, Copy)]
pub(crate) struct PassTimer<'a> {
    device: &'a ash::Device,
    cmd: vk::CommandBuffer,
    pool: vk::QueryPool,
    ascii: bool,
}

impl PassTimer<'_> {
    pub fn start(self, pass: u32) {
        if !self.ascii {
            self.mark(vk::PipelineStageFlags2::TOP_OF_PIPE, pass * 2);
        }
    }

    pub fn end(self, pass: u32) {
        if !self.ascii {
            self.mark(vk::PipelineStageFlags2::BOTTOM_OF_PIPE, pass * 2 + 1);
        }
    }

    pub fn end_ascii(self) {
        if self.ascii {
            self.mark(vk::PipelineStageFlags2::BOTTOM_OF_PIPE, 1);
        }
    }

    fn mark(self, stage: vk::PipelineStageFlags2, query: u32) {
        if self.pool != vk::QueryPool::null() {
            unsafe {
                self.device
                    .cmd_write_timestamp2(self.cmd, stage, self.pool, query)
            };
        }
    }
}

pub(crate) struct Commands {
    pub acquire: vk::Fence,
    acquire_submission: WsiSubmission,
    fence: vk::Fence,
    submission: Submission,
    vertices: HostBuffer,
    material_details: Option<HostBuffer>,
    material_uvs: Option<HostBuffer>,
    draw_descriptors: DrawDescriptors,
    project_surfaces: project_surface::Pipelines,
    terrain: Option<TerrainBindings>,
    visibility: IndexedVisibility,
    mesh_staging: Option<HostBuffer>,
    mesh_upload_bytes: usize,
    oit: OitCache,
    fxaa: Option<Fxaa>,
    radiance_2d: Option<Radiance2d>,
    ascii_overlay: Option<AsciiOverlay>,
    pool: vk::CommandPool,
    command: vk::CommandBuffer,
    timestamps: vk::QueryPool,
    timed_passes: usize,
    timed_ascii: bool,
    surface_uses_bloom_slot: bool,
    local_shadow_timed: bool,
    gpu: Rc<Gpu>,
}

impl Commands {
    pub fn new(gpu: Rc<Gpu>, timing: bool) -> Result<Self> {
        let mut frame = Self {
            acquire: vk::Fence::null(),
            acquire_submission: WsiSubmission::Idle,
            fence: vk::Fence::null(),
            submission: Submission::Idle,
            vertices: HostBuffer::new(
                gpu.clone(),
                MAX_FRAME_VERTICES * size_of::<Vertex>(),
                vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?,
            material_details: None,
            material_uvs: None,
            draw_descriptors: DrawDescriptors::default(),
            project_surfaces: Default::default(),
            terrain: None,
            visibility: IndexedVisibility::default(),
            mesh_staging: None,
            mesh_upload_bytes: 0,
            oit: OitCache::default(),
            fxaa: None,
            radiance_2d: None,
            ascii_overlay: None,
            pool: vk::CommandPool::null(),
            command: vk::CommandBuffer::null(),
            timestamps: vk::QueryPool::null(),
            timed_passes: 0,
            timed_ascii: false,
            surface_uses_bloom_slot: false,
            local_shadow_timed: false,
            gpu,
        };
        let device = &frame.gpu.device;
        unsafe {
            frame.acquire = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            frame.fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            frame.pool = device.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(frame.gpu.queue_family),
                None,
            )?;
            frame.command = device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(frame.pool)
                    .command_buffer_count(1),
            )?[0];
            if timing {
                frame.timestamps = device.create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(TIMESTAMP_COUNT),
                    None,
                )?;
            }
        }
        Ok(frame)
    }

    pub fn wait(&mut self) -> Result<()> {
        self.wait_submission()
            .context("wait for Vulkan render submission")
    }

    pub(crate) fn indexed_mesh_upload_bytes(&self) -> usize {
        self.mesh_upload_bytes
    }

    pub fn retire_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.wait()?;
        self.draw_descriptors.remove(texture);
        if let Some(terrain) = &mut self.terrain {
            terrain.retire_texture(texture);
        }
        Ok(())
    }

    pub fn retire_oit(&mut self) {
        self.oit = OitCache::default();
    }

    #[cfg(test)]
    pub fn cached_detail_sets(&self) -> usize {
        self.draw_descriptors.detail_count()
    }

    #[cfg(test)]
    pub fn cached_sampled_sets(&self) -> usize {
        self.draw_descriptors.sampled_count()
    }

    #[cfg(test)]
    pub fn indexed_shadow_binding(&self, tile: usize) -> Option<(vk::Buffer, u32)> {
        self.visibility
            .shadow_geometry(tile)
            .map(|geometry| geometry.instance_binding())
    }

    pub fn wait_submission(&mut self) -> ash::prelude::VkResult<()> {
        let result = match self.submission {
            Submission::Idle => return Ok(()),
            Submission::Pending => self.gpu.wait_submission(self.fence),
            Submission::Indeterminate => self.gpu.recover_submission(self.fence),
        };
        self.submission = if submission_retired(result) {
            self.mesh_staging = None;
            Submission::Idle
        } else {
            Submission::Indeterminate
        };
        result
    }

    pub fn on_acquire(&mut self) {
        self.acquire_submission = WsiSubmission::Pending;
    }

    pub fn retire_acquire(&mut self) -> ash::prelude::VkResult<()> {
        self.acquire_submission.retire(&self.gpu, self.acquire)
    }

    pub fn wait_acquire(&mut self) -> Result<()> {
        self.retire_acquire()?;
        unsafe { self.gpu.device.reset_fences(&[self.acquire]) }?;
        Ok(())
    }

    pub fn render(
        &mut self,
        target: DrawTarget<'_>,
        mut frame: Frame<'_>,
        textures: &TextureSlots<Texture>,
        bindings: &mut TextureBindings,
        mut lighting: Option<&mut Lighting>,
    ) -> Result<()> {
        debug_assert!(matches!(self.submission, Submission::Idle));
        if let Some(scene) = &mut frame.lighting
            && scene.uses_screen_edges()
            && (target.ascii.is_some()
                || lighting
                    .as_ref()
                    .is_some_and(|lighting| !lighting.supports_screen_edges()))
        {
            scene.uniforms.screen_edges = Default::default();
        }
        let terrain = if let Some(paint) = frame.terrain {
            if self.terrain.is_none() {
                self.terrain = Some(TerrainBindings::new(&self.gpu, bindings)?);
            }
            let terrain = self.terrain.as_mut().expect("allocated terrain bindings");
            let set = terrain.prepare(paint, textures)?;
            Some((terrain.layout(), set))
        } else {
            None
        };
        let anti_aliasing = target.pipelines.anti_aliasing();
        if !frame.project_surfaces.is_empty() {
            self.project_surfaces.prepare(
                &self.gpu,
                target.format.format,
                anti_aliasing,
                bindings.layout,
                frame,
            )?;
        }
        if anti_aliasing == AntiAliasing::Fxaa {
            if self.fxaa.as_ref().is_some_and(|fxaa| !fxaa.matches(target)) {
                self.fxaa = None;
            }
            if self.fxaa.is_none() {
                self.fxaa = Some(Fxaa::new(&self.gpu, target, bindings)?);
            }
        } else {
            self.fxaa = None;
        }
        let requested = frame.indexed_transparency();
        if requested == IndexedTransparency::Sorted {
            self.oit.release_targets();
        }
        let local_update = lighting
            .as_deref_mut()
            .map(|lighting| lighting.prepare_local_shadow_update(frame))
            .transpose()?
            .unwrap_or_default();
        if local_update == LocalShadowUpdate::Redraw {
            self.visibility.release_static_shadow_tiles();
        }
        let mut indexed_blend = None;
        let mut visibility_inputs = IndexedFrameInputs::default();
        if frame.visibility.is_some() {
            let config = target
                .pipelines
                .oit_config(target.extent, frame.lighting.is_some());
            let mode = if requested == IndexedTransparency::Weighted
                && frame
                    .draws
                    .iter()
                    .any(|draw| draw.alpha == AlphaMode::Blend)
            {
                self.oit.mode(&self.gpu, config)?
            } else {
                IndexedTransparency::Sorted
            };
            visibility_inputs = self.visibility.prepare(
                &self.gpu,
                frame,
                mode,
                anti_aliasing != AntiAliasing::Msaa4x,
                local_update,
            )?;
            if self.visibility.blend_geometry().is_some() {
                indexed_blend = Some(match mode {
                    IndexedTransparency::Sorted => Blend::SourceOver,
                    IndexedTransparency::Weighted => {
                        self.oit.prepare(&self.gpu, config)?;
                        Blend::Additive
                    }
                });
            }
        }
        let weighted = indexed_blend == Some(Blend::Additive);
        let aa = RasterAa::new(anti_aliasing);
        visibility_inputs.weighted = weighted;
        self.timed_ascii = target.ascii.is_some();
        if let Some(output) = target.ascii {
            let mut draws = frame
                .stream_draws()
                .iter()
                .copied()
                .filter(|draw| {
                    if let Some(lighting) = frame.lighting {
                        lighting.shows_overlay() && draw.is_hdr_overlay()
                    } else {
                        draw.is_screen_overlay()
                    }
                })
                .peekable();
            if draws.peek().is_some() {
                if self
                    .ascii_overlay
                    .as_ref()
                    .is_none_or(|overlay| overlay.format != output.format)
                {
                    self.ascii_overlay = Some(AsciiOverlay::new(self.gpu.clone(), output.format)?);
                }
                self.ascii_overlay
                    .as_mut()
                    .expect("ASCII overlay was allocated")
                    .prepare(bindings.layout, draws)?;
            }
        }
        if let Some(frame_lighting) = frame.lighting {
            let bloom = frame_lighting.uses_bloom();
            let surface = frame_lighting.uses_ao() || frame_lighting.uses_screen_edges();
            self.timed_passes = if self.timed_ascii {
                1
            } else {
                3 + usize::from(bloom) + usize::from(surface)
            };
            self.surface_uses_bloom_slot = !self.timed_ascii && surface && !bloom;
            let lighting = lighting.context("lighting resources were not prepared")?;
            let reuse_local_atlas = local_update == LocalShadowUpdate::Reuse;
            self.local_shadow_timed =
                !self.timed_ascii && frame_lighting.uses_local_shadows() && !reuse_local_atlas;
            if reuse_local_atlas {
                visibility_inputs.shadows.reuse_local_atlas();
            }
            let plan = lighting_plan_with_visibility(
                target.frame_output(),
                frame,
                None,
                visibility_inputs,
                aa,
            );
            lighting.prepare_effects(frame_lighting, plan)?;
            if let Some((layout, _)) = terrain {
                lighting.prepare_terrain(
                    layout,
                    frame_lighting.uses_ao(),
                    plan.uses_radiance_3d(),
                )?;
            }
            let kinds = lighting.prepare_draws(
                frame,
                textures,
                bindings,
                indexed_blend,
                self.timed_ascii,
            )?;
            if kinds.custom_sprite_sampling {
                self.draw_descriptors
                    .prepare_hdr_sprites(&self.gpu, bindings, textures, frame)?;
            }
            let inputs = plan.inputs();
            lighting.upload_inputs(frame_lighting, target.format, inputs)?;
            let vertices = inputs.vertex_streams();
            debug_assert_eq!(
                kinds.uses_vertices(),
                vertices.contains(VertexStream::Vertices)
            );
            self.prepare_vertices(frame, vertices)?;
            let streams = DrawStreams {
                plan,
                vertices: self.vertices.handle(),
                material_streams: kinds.materials.then(|| {
                    [
                        self.vertices.handle(),
                        self.material_details
                            .as_ref()
                            .expect("HDR material details were uploaded")
                            .handle(),
                        self.material_uvs
                            .as_ref()
                            .expect("HDR material UVs were uploaded")
                            .handle(),
                    ]
                }),
                terrain: terrain.map(|(_, set)| set),
                textures,
                draw_descriptors: &self.draw_descriptors,
                ascii_overlay: self.ascii_overlay.as_ref(),
                kinds,
                indexed: frame.visibility.as_ref().map(|_| &self.visibility),
                oit: weighted.then(|| self.oit.targets()),
            };
            self.begin()?;
            lighting.record(
                self.command,
                target,
                frame,
                self.timer(),
                streams,
                self.fxaa.as_ref(),
            );
            self.submit(target.destination)?;
            lighting.on_submit(plan);
        } else {
            if let Some(lighting) = lighting {
                lighting.release_edge_only_surface();
            }
            self.draw_descriptors
                .prepare(&self.gpu, bindings, textures, frame)?;
            self.timed_passes = 1;
            self.surface_uses_bloom_slot = false;
            self.local_shadow_timed = false;
            let plan =
                raster_plan_with_visibility(frame, target.frame_output(), visibility_inputs, aa);
            target
                .pipelines
                .prepare_draws(frame.stream_draws(), bindings)?;
            if let Some((layout, _)) = terrain {
                target.pipelines.prepare_terrain(layout)?;
            }
            self.prepare_vertices(frame, plan.streams())?;
            let indexed = if let Some(batch) = &frame.visibility {
                self.visibility.draw(
                    &batch.view,
                    frame.draws,
                    target.pipelines,
                    bindings,
                    weighted,
                )?
            } else {
                None
            };
            let cascade_groups = if let Some(lighting) = frame.radiance_2d {
                if self.radiance_2d.is_none() {
                    self.radiance_2d = Some(Radiance2d::new(&self.gpu)?);
                }
                Some(
                    self.radiance_2d
                        .as_mut()
                        .expect("allocated radiance cascades")
                        .prepare(&self.gpu, target, bindings.layout, lighting)?,
                )
            } else {
                None
            };
            self.begin()?;
            if let Some(groups) = cascade_groups {
                self.timer().start(0);
                self.radiance_2d
                    .as_ref()
                    .expect("prepared radiance cascades")
                    .record(&self.gpu.device, self.command, groups);
            }
            self.record_basic(
                target,
                frame,
                plan,
                indexed.as_ref(),
                weighted.then(|| self.oit.targets()),
            );
            self.submit(target.destination)?;
        }
        Ok(())
    }

    fn prepare_vertices(&mut self, frame: Frame<'_>, streams: VertexStreams) -> Result<()> {
        for stream in streams.iter() {
            match stream {
                VertexStream::Vertices => self
                    .vertices
                    .write(&[bytemuck::cast_slice(frame.vertices)])?,
                VertexStream::MaterialDetails => Self::write_optional_vertices(
                    &self.gpu,
                    &mut self.material_details,
                    frame.material_details,
                )?,
                VertexStream::MaterialUvs => Self::write_optional_vertices(
                    &self.gpu,
                    &mut self.material_uvs,
                    frame.material_uvs,
                )?,
                VertexStream::Motion => {
                    unreachable!("native Vulkan does not use temporal vertex streams")
                }
            }
        }
        Ok(())
    }

    fn write_optional_vertices<T: bytemuck::Pod>(
        gpu: &Rc<Gpu>,
        buffer: &mut Option<HostBuffer>,
        vertices: &[T],
    ) -> Result<()> {
        if buffer.is_none() {
            *buffer = Some(HostBuffer::new(
                gpu.clone(),
                MAX_FRAME_VERTICES * size_of::<T>(),
                vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?);
        }
        buffer
            .as_ref()
            .expect("vertex buffer was allocated")
            .write(&[bytemuck::cast_slice(vertices)])
    }

    fn timer(&self) -> PassTimer<'_> {
        PassTimer {
            device: &self.gpu.device,
            cmd: self.command,
            pool: self.timestamps,
            ascii: self.timed_ascii,
        }
    }

    fn begin(&self) -> Result<()> {
        let device = &self.gpu.device;
        unsafe {
            device.reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())?;
            device.begin_command_buffer(
                self.command,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
        }
        if self.timestamps != vk::QueryPool::null() {
            unsafe {
                device.cmd_reset_query_pool(self.command, self.timestamps, 0, TIMESTAMP_COUNT)
            };
        }
        if self.timed_ascii {
            self.timer().mark(vk::PipelineStageFlags2::TOP_OF_PIPE, 0);
        }
        self.visibility.record_mesh_upload(device, self.command);
        Ok(())
    }

    fn submit(&mut self, destination: Destination<'_>) -> Result<()> {
        let device = &self.gpu.device;
        unsafe {
            device.end_command_buffer(self.command)?;
            device.reset_fences(&[self.fence])?;
            let signal = match destination {
                Destination::Present(signal) => Some(signal),
                _ => None,
            };
            let commands = [self.command];
            let submission = vk::SubmitInfo::default()
                .signal_semaphores(signal.as_slice())
                .command_buffers(&commands);
            let result = device.queue_submit(self.gpu.queue, &[submission], self.fence);
            self.submission = match result {
                Ok(()) => Submission::Pending,
                Err(
                    vk::Result::ERROR_DEVICE_LOST
                    | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                    | vk::Result::ERROR_OUT_OF_HOST_MEMORY,
                ) => Submission::Idle,
                Err(_) => Submission::Indeterminate,
            };
            result?;
        }
        self.mesh_staging = self.visibility.take_mesh_staging();
        self.mesh_upload_bytes = self
            .mesh_staging
            .as_ref()
            .map_or(0, |staging| staging.allocation().size);
        Ok(())
    }

    pub fn elapsed_ns(&mut self) -> Result<Option<f64>> {
        Ok(self
            .elapsed_passes()?
            .map(|passes| passes.into_iter().sum()))
    }

    pub fn elapsed_passes(&mut self) -> Result<Option<[f64; LIGHTING_PASSES]>> {
        if self.timestamps == vk::QueryPool::null() {
            return Ok(None);
        }
        self.wait()?;
        let mut ticks = [[0_u64; 2]; LIGHTING_PASSES];
        let queries = ticks[..self.timed_passes].as_flattened_mut();
        unsafe {
            self.gpu.device.get_query_pool_results(
                self.timestamps,
                0,
                queries,
                vk::QueryResultFlags::TYPE_64,
            )
        }
        .context("read Vulkan GPU timestamps")?;
        if self.local_shadow_timed {
            unsafe {
                self.gpu.device.get_query_pool_results(
                    self.timestamps,
                    LOCAL_SHADOW_PASS * 2,
                    &mut ticks[LOCAL_SHADOW_PASS as usize],
                    vk::QueryResultFlags::TYPE_64,
                )
            }
            .context("read Vulkan local shadow timestamps")?;
        }
        if self.surface_uses_bloom_slot {
            ticks.swap(3, 4);
        }
        let mask = u64::MAX >> (64 - self.gpu.timestamp_bits);
        Ok(Some(ticks.map(|[start, end]| {
            (end.wrapping_sub(start) & mask) as f64 * self.gpu.timestamp_period
        })))
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        unsafe {
            device.destroy_query_pool(self.timestamps, None);
            device.destroy_command_pool(self.pool, None);
            device.destroy_fence(self.fence, None);
            device.destroy_fence(self.acquire, None);
        }
    }
}

pub(crate) fn image_barrier(
    image: vk::Image,
    aspect: vk::ImageAspectFlags,
) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(subresource(aspect))
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
}

pub(crate) fn image_scope(
    usage: Option<Usage>,
) -> (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2) {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
    match usage {
        None => (Layout::UNDEFINED, Stage::NONE, Access::NONE),
        Some(Usage::ColorAttachment | Usage::ResolveDestination) => (
            Layout::COLOR_ATTACHMENT_OPTIMAL,
            Stage::COLOR_ATTACHMENT_OUTPUT,
            Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE,
        ),
        Some(Usage::DepthAttachment) => (
            Layout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS,
            Access::DEPTH_STENCIL_ATTACHMENT_READ | Access::DEPTH_STENCIL_ATTACHMENT_WRITE,
        ),
        Some(Usage::DepthTest) => (
            Layout::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
            Stage::EARLY_FRAGMENT_TESTS | Stage::LATE_FRAGMENT_TESTS,
            Access::DEPTH_STENCIL_ATTACHMENT_READ,
        ),
        Some(Usage::Sampled) => (
            Layout::SHADER_READ_ONLY_OPTIMAL,
            Stage::FRAGMENT_SHADER,
            Access::SHADER_SAMPLED_READ,
        ),
        Some(Usage::TransferSource) => (
            Layout::TRANSFER_SRC_OPTIMAL,
            Stage::COPY,
            Access::TRANSFER_READ,
        ),
        Some(Usage::Present) => (Layout::PRESENT_SRC_KHR, Stage::NONE, Access::NONE),
        Some(other) => unreachable!("invalid built-in presentation usage: {other:?}"),
    }
}
