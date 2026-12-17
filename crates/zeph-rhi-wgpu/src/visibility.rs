use anyhow::{Result, ensure};
use wgpu::BufferUsages as Usage;
use zeph_rhi::{
    AlphaMode, BufferUpdate, Draw, Extent, Frame, IndexedFrameInputs, IndexedTransparency,
    LocalShadowUpdate, ResidentVisibilityInstances, VISIBILITY_INDICES, VisibilityFrame,
    VisibilityGroupRanges, VisibilityInputs, VisibilityInstance, VisibilityLodBins,
    VisibilityLodRanges, VisibilityLodView, VisibilityMesh, VisibilityView,
};

use crate::{attachments::DEPTH_FORMAT, gpu_errors, texture::Textures, timing::Timing};

mod affine_preparation;
mod authored_cull;
mod basis_stream;
mod blend;
pub(crate) mod counted;
mod cull;
mod diagnostics;
mod direct_selection;
mod indexed_hdr;
mod lod_cull;
mod material;
mod mixed_cull;
mod mixed_lod_cull;
mod packing;
mod shadows;
mod stable;
mod temporal;
mod translation;
mod upload;

use affine_preparation::AffinePreparation;
use basis_stream::CameraBasisStream;
pub(crate) use basis_stream::{HDR_BASIS, prepared_normals};
use blend::BlendInstances;
pub(super) use blend::{IndexedBlendWork, draw_run};
pub(super) use cull::UploadDiagnostic;
pub(super) use cull::{Culler, DRAW_BYTES};
pub(super) use cull::{capacity, supports_draw_count};
pub use diagnostics::{IndexedShadeSubmission, IndexedVisibility, VisibilityComputeLimit};
use direct_selection::{DirectSelection, same_selection_view};
pub(super) use indexed_hdr::{IndexedCamera, IndexedGeometry};
pub(super) use material::{INDEXED_BASIS_BUFFERS, INDEXED_MATERIAL_BUFFERS};
use material::{MaterialPass, MaterialPipelines};
pub(crate) use mixed_lod_cull::FUSED_TRANSLATION_STORAGE_BUFFERS;
pub(crate) use packing::MaterialPacking;
pub(super) use shadows::IndexedShadowWork;
use shadows::ShadowInstances;
pub(crate) use temporal::IndexedTemporalPass;
use upload::MeshBuffers;
pub(crate) use upload::RayMesh;

pub(super) fn compute_batch_limit(
    device: &wgpu::Device,
    batch: VisibilityFrame<'_>,
    draws: &[Draw],
) -> Option<VisibilityComputeLimit> {
    let levels = lod_cull::level_count(batch);
    let supported = match (is_grouped(batch), levels > 1) {
        _ if authored_cull::wide(batch) => authored_cull::supported(device, batch),
        (true, true) => mixed_lod_cull::supported(device),
        (true, false) => mixed_cull::supported(device),
        (false, true) => lod_cull::supported(device),
        (false, false) => {
            !batch
                .resident_instances()
                .is_some_and(ResidentVisibilityInstances::has_motion_slots)
                || stable::supported(device)
        }
    };
    if !supported {
        Some(VisibilityComputeLimit::BatchLayout)
    } else if !supports_draw_count(device, draws.len().max(1) * levels) {
        Some(VisibilityComputeLimit::DrawCount)
    } else if !has_solid_ranges(draws) {
        Some(VisibilityComputeLimit::BlendOnly)
    } else {
        None
    }
}

pub(super) fn temporal_cull_view(view: VisibilityView, extent: Extent) -> Result<VisibilityView> {
    let mut clip = *view.clip_from_world();
    let width = extent.width as f32;
    let height = extent.height as f32;
    // Keep geometry that can enter any of the half-pixel jitter phases.
    for column in &mut clip {
        column[0] *= width / (width + 1.0);
        column[1] *= height / (height + 1.0);
    }
    VisibilityView::with_eye(clip, *view.eye())
}

type DrawBuffers<'a> = (&'a wgpu::Buffer, Option<[&'a wgpu::Buffer; 2]>);

#[derive(Clone, Copy)]
pub(super) struct VisibilityRaster {
    pub target: (wgpu::TextureFormat, u32),
    pub mode: Option<IndexedTransparency>,
    pub temporal: bool,
    pub shadow_receiver: bool,
    pub local_shadow_update: LocalShadowUpdate,
}

const INDEXED_PLAIN_BUFFERS: [wgpu::VertexBufferLayout<'static>; 2] = [
    wgpu::VertexBufferLayout {
        array_stride: size_of::<[f32; 4]>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x4],
    },
    wgpu::VertexBufferLayout {
        array_stride: size_of::<VisibilityInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![1 => Float32x4, 2 => Float32x4],
    },
];

#[derive(Default)]
pub(super) struct Visibility {
    ray_shadows: bool,
    wide_culling: bool,
    compact_vertices: bool,
    frame_inputs: IndexedFrameInputs,
    pub(super) upload_diagnostic: Option<UploadDiagnostic>,
    culler: Option<Culler>,
    indirect: [DrawPipelines; 3],
    direct: Option<Box<CpuBatch>>,
    cube: Option<MeshBuffers>,
    mesh: Option<(VisibilityMesh, MeshBuffers)>,
    pub(super) mesh_upload_bytes: usize,
    mesh_copy_bytes: usize,
    shadows: ShadowInstances,
    blend: BlendInstances,
    affine_preparation: AffinePreparation,
    shared_affine_material: bool,
}

impl Visibility {
    pub(super) fn new(ray_shadows: bool, backend: wgpu::Backend) -> Self {
        Self {
            ray_shadows,
            wide_culling: !ray_shadows
                && std::env::var_os("ZEPH_WIDE_CULLING").is_some_and(|value| value == "1"),
            compact_vertices: !ray_shadows
                && std::env::var_os("ZEPH_COMPACT_VERTICES").is_none_or(|value| value != "0"),
            affine_preparation: AffinePreparation::new(backend),
            shared_affine_material: backend == wgpu::Backend::Dx12,
            ..Self::default()
        }
    }

    pub(super) fn frame_inputs(&self) -> IndexedFrameInputs {
        self.frame_inputs
    }

    pub(super) fn clear_affine_preparation(&mut self) {
        self.affine_preparation.retain_request(None);
    }

    #[cfg(windows)]
    pub(super) fn join_affine_preparation(&mut self) {
        self.affine_preparation.join();
    }

    #[cfg(test)]
    pub(crate) fn affine_preparation_counts(&self) -> (usize, usize) {
        self.affine_preparation.counts()
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Frame<'_>,
        raster: VisibilityRaster,
        textures: &mut Textures,
        gpu: bool,
    ) -> Result<()> {
        self.frame_inputs = IndexedFrameInputs::default();
        if let Some(diagnostic) = &mut self.upload_diagnostic {
            diagnostic.sample = None;
        }
        let batch = frame.visibility.unwrap();
        let basis = batch
            .resident_instances()
            .is_some_and(|resident| !resident.bases().is_empty());
        ensure!(
            !basis || !gpu,
            "indexed instance bases require direct raster"
        );
        self.prepare_mesh(device, queue, batch.mesh(), frame.lighting.is_some())?;

        if frame.lighting.is_none() {
            MaterialPipelines::prepare_textures(
                device,
                textures,
                frame.draws,
                raster.mode.is_some(),
            )?;
        }
        let target = (!raster.temporal && frame.lighting.is_none()).then_some(raster.target);
        let rest_basis = self.shared_affine_material
            && !gpu
            && target.is_some()
            && !frame.draws.is_empty()
            && batch.may_use_script_bases();
        let affine =
            self.affine_preparation
                .observe(batch, frame.draws, target.filter(|_| !rest_basis));
        self.frame_inputs.blend = self.blend.prepare(device, queue, frame, raster, textures)?;
        self.frame_inputs.blend_camera_uploaded = self.frame_inputs.blend != BufferUpdate::None
            && !raster.temporal
            && frame.lighting.is_none();
        if !has_solid_ranges(frame.draws) {
            if let Some(culler) = self.culler.as_mut() {
                culler.invalidate_lods();
            }
            return Ok(());
        }

        if batch.mesh().is_some()
            && frame.lighting.is_some_and(|scene| {
                scene.needs_directional_shadow_depth() || scene.uses_local_shadows()
            })
        {
            self.prepare_shadow_vertices(device, queue, batch.has_deforming_geometry(), || {
                std::env::var("ZEPH_COMPACT_SHADOWS").ok()
            })?;
        }

        if gpu {
            let capacity = batch.instance_count().max(1);
            let recreated = self
                .culler
                .as_ref()
                .is_none_or(|culler| culler.capacity() < capacity);
            if recreated {
                self.culler = Some(gpu_errors(
                    device,
                    "creating wgpu visibility culler",
                    || Culler::new(device, capacity),
                )??);
                self.indirect = Default::default();
            }
            let culler = self.culler.as_mut().unwrap();
            let (update, index_count_uploaded) =
                culler.write(device, queue, batch, true, self.upload_diagnostic.as_mut())?;
            let lod = batch.lod_view().is_some();
            let ranges = if is_grouped(batch) {
                culler.prepare_group_draws(device, queue, batch, frame.draws)?
            } else if lod {
                culler.prepare_lod_draws(device, queue, batch, frame.draws)?
            } else {
                culler.prepare_draws(device, queue, frame.draws)?
            };
            if let Some(target) = target {
                let (view, storage) = culler.draw_buffers();
                let (_, arguments) = culler.material_indirect(frame.draws.len());
                self.indirect[arguments.pipeline_index()].prepare(
                    device,
                    textures,
                    (view, Some(storage)),
                    target,
                    frame.draws,
                    false,
                )?;
            }
            let index_count_uploaded = index_count_uploaded || recreated;
            self.frame_inputs.camera = update.camera(index_count_uploaded, ranges);
        } else {
            if let Some(culler) = self.culler.as_mut() {
                culler.invalidate_lods();
            }
            if self.direct.is_none() {
                self.direct = Some(gpu_errors(
                    device,
                    "creating wgpu CPU visibility resources",
                    || Box::new(CpuBatch::new(device)),
                )?);
            }
            if let Some(target) = target {
                let direct = self.direct.as_mut().unwrap();
                if let Some(request) = affine.filter(|_| basis) {
                    self.affine_preparation.adopt(request, device, direct)?;
                }
                direct.pipelines.prepare(
                    device,
                    textures,
                    (&direct.view, None),
                    target,
                    frame.draws,
                    basis || rest_basis,
                )?;
            }
            let direct = self.direct.as_mut().unwrap();
            let visible = raster.mode.and_then(|_| self.blend.visible_ids());
            if direct
                .basis
                .set_normals(basis && frame.lighting.is_some() && prepared_normals(device))
            {
                direct.resident = None;
                direct.selection.invalidate();
            }
            self.frame_inputs.camera = direct.write(device, queue, batch, visible)?;
            direct.prepare_rest_basis(device, rest_basis)?;
        }
        if let Some(request) = affine.filter(|_| !basis) {
            self.affine_preparation
                .start(request, device, textures, self.direct.as_deref())?;
        }
        if let Some(lighting) = frame.lighting {
            self.frame_inputs.shadows = self.shadows.prepare(
                device,
                queue,
                batch
                    .resident_instances()
                    .expect("indexed HDR resident instances"),
                &lighting,
                (
                    raster.shadow_receiver.then_some(batch.view),
                    raster.local_shadow_update,
                ),
                gpu,
            )?;
        }
        Ok(())
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: Frame<'_>,
        timing: Option<&Timing>,
    ) {
        self.culler
            .as_ref()
            .expect("prepared wgpu visibility culler")
            .encode(
                encoder,
                frame.visibility.unwrap().instance_count(),
                frame.draws.len(),
                timing.map(|timing| {
                    timing.compute_writes(
                        frame
                            .lighting
                            .map_or(0, |lighting| timing.lighting_visibility_index(lighting)),
                    )
                }),
            );
    }

    pub(super) fn commit_candidate_fill(&self) {
        if matches!(
            self.frame_inputs.camera,
            VisibilityInputs::TranslatedIndirect { .. }
        ) {
            self.culler.as_ref().unwrap().commit_candidate_fill();
        }
    }

    pub(super) fn direct_index_count(&self, batch: VisibilityFrame<'_>, draws: &[Draw]) -> usize {
        if !has_solid_ranges(draws) {
            return 0;
        }
        let direct = self.direct.as_ref().unwrap();
        if let Some((mesh, ranges)) = batch.mesh().zip(direct.groups.as_ref()) {
            return draws
                .iter()
                .enumerate()
                .filter(|(_, draw)| draw.alpha != AlphaMode::Blend)
                .map(|(index, draw)| {
                    ranges.range(mesh.draw_group(index)).len() * draw.vertex_count as usize
                })
                .sum();
        }
        if let Some((mesh, ranges)) = batch.mesh().zip(direct.tiers.as_ref()) {
            let count = |index, base: std::ops::Range<u32>| {
                ranges
                    .iter_for_group(mesh.draw_group(index))
                    .map(|(level, instances)| {
                        instances.len() * mesh.lod_index_range(level, index, base.clone()).len()
                    })
                    .sum::<usize>()
            };
            if draws.is_empty() {
                return count(0, 0..index_count(batch) as u32);
            }
            return draws
                .iter()
                .enumerate()
                .filter(|(_, draw)| draw.alpha != AlphaMode::Blend)
                .map(|(index, draw)| {
                    count(
                        index,
                        draw.first_vertex..draw.first_vertex + draw.vertex_count,
                    )
                })
                .sum();
        }
        let indices = if draws.is_empty() {
            index_count(batch)
        } else {
            draws
                .iter()
                .filter(|draw| draw.alpha != AlphaMode::Blend)
                .map(|draw| draw.vertex_count as usize)
                .sum()
        };
        direct.visible.len() * indices
    }

    pub(super) fn indirect_arguments(&self) -> &wgpu::Buffer {
        &self
            .culler
            .as_ref()
            .expect("prepared wgpu visibility culler")
            .indirect
    }

    pub(super) fn indexed_shadow_work(&self, draws: &[Draw]) -> IndexedShadowWork {
        if has_solid_ranges(draws) {
            self.shadows.work()
        } else {
            IndexedShadowWork::default()
        }
    }

    pub(super) fn release_static_shadow_buffers(&mut self) {
        self.shadows.release_static_local();
    }

    pub(super) fn indexed_blend_work(&self, draws: &[Draw]) -> IndexedBlendWork {
        self.blend.work(draws)
    }

    pub(super) fn has_indexed_blends(&self) -> bool {
        self.blend.draws().is_some()
    }

    pub(super) fn draw_opaque(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: Frame<'_>,
        textures: &Textures,
        gpu: bool,
    ) {
        if has_solid_ranges(frame.draws) {
            self.geometry(frame.visibility.unwrap()).bind(pass);
            self.draw_solid(pass, frame, textures, gpu);
        }
    }

    pub(super) fn draw_blend(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: Frame<'_>,
        textures: &Textures,
        mode: IndexedTransparency,
    ) {
        self.geometry(frame.visibility.unwrap()).bind(pass);
        self.blend.draw_raster(pass, textures, frame.draws, mode);
    }

    pub(super) fn write_blend_view(&self, queue: &wgpu::Queue, view: VisibilityView) {
        self.blend.write_view(queue, view);
    }

    fn geometry(&self, batch: VisibilityFrame<'_>) -> &MeshBuffers {
        if batch.mesh().is_some() {
            &self.mesh.as_ref().unwrap().1
        } else {
            self.cube.as_ref().unwrap()
        }
    }

    pub(crate) fn ray_mesh(&self) -> Option<RayMesh<'_>> {
        self.mesh.as_ref()?.1.ray_mesh()
    }

    fn draw_solid(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: Frame<'_>,
        textures: &Textures,
        gpu: bool,
    ) {
        let camera = self.indexed_camera(frame, gpu);
        let mut basis = None;
        let pipelines = match camera {
            IndexedCamera::Empty => return,
            IndexedCamera::Indirect { ranges, .. } => &self.indirect[ranges.pipeline_index()],
            IndexedCamera::Direct { instances, .. } => {
                pass.set_vertex_buffer(1, instances.slice(..));
                let direct = self.direct.as_ref().unwrap();
                basis = direct.raster_basis();
                if let Some(basis) = basis {
                    pass.set_vertex_buffer(2, basis.slice(..));
                }
                &direct.pipelines
            }
        };
        if frame.draws.is_empty() {
            pipelines.plain.as_ref().unwrap().bind(pass);
            camera.draw(pass, 0, 0, index_count(frame.visibility.unwrap()) as u32);
        } else {
            let material = pipelines.material[usize::from(basis.is_some())]
                .as_ref()
                .unwrap();
            pass.set_bind_group(3, &material.view, &[]);
            for (range, &draw) in frame.draws.iter().enumerate() {
                if draw.alpha == AlphaMode::Blend {
                    continue;
                }
                material.bind_material(pass, textures, draw);
                camera.draw(pass, range, draw.first_vertex, draw.vertex_count);
            }
        }
    }
}

#[derive(Default)]
struct DrawPipelines {
    plain: Option<Pipeline>,
    material: [Option<MaterialPipelines>; 2],
}

impl DrawPipelines {
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        textures: &mut Textures,
        buffers: DrawBuffers<'_>,
        target: (wgpu::TextureFormat, u32),
        draws: &[Draw],
        basis: bool,
    ) -> Result<()> {
        if draws.is_empty() {
            Pipeline::prepare(&mut self.plain, device, target, buffers)
        } else {
            MaterialPipelines::prepare(
                &mut self.material[usize::from(basis)],
                device,
                textures,
                buffers,
                target,
                MaterialPass::Solid(draws),
                basis,
            )
        }
    }
}

struct CpuBatch {
    pipelines: DrawPipelines,
    camera_occlusion: Vec<bool>,
    view: wgpu::Buffer,
    instances: Option<wgpu::Buffer>,
    visible: Vec<VisibilityInstance>,
    source_slots: Vec<u32>,
    resident: Option<(ResidentVisibilityInstances, VisibilityView, bool)>,
    selection: DirectSelection,
    basis: CameraBasisStream,
    rest_basis: Option<wgpu::Buffer>,
    use_rest_basis: bool,
    lod_key: Option<(VisibilityLodView, VisibilityMesh)>,
    lod_bins: VisibilityLodBins,
    tiers: Option<VisibilityLodRanges>,
    groups: Option<VisibilityGroupRanges>,
}

impl CpuBatch {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            pipelines: DrawPipelines::default(),
            camera_occlusion: Vec::new(),
            view: buffer(
                device,
                "Indexed visibility camera",
                size_of::<VisibilityView>() as u64,
                Usage::UNIFORM | Usage::COPY_DST,
            ),
            instances: None,
            visible: Vec::new(),
            source_slots: Vec::new(),
            resident: None,
            selection: DirectSelection::default(),
            basis: CameraBasisStream::default(),
            rest_basis: None,
            use_rest_basis: false,
            lod_key: None,
            lod_bins: VisibilityLodBins::default(),
            tiers: None,
            groups: None,
        }
    }

    fn prepare_rest_basis(&mut self, device: &wgpu::Device, enabled: bool) -> Result<()> {
        self.use_rest_basis = enabled && self.basis.get().is_none() && !self.visible.is_empty();
        if self.use_rest_basis {
            let size = (self.visible.len() * size_of::<[[f32; 4]; 3]>()) as u64;
            if self
                .rest_basis
                .as_ref()
                .is_none_or(|buffer| buffer.size() < size)
            {
                self.rest_basis = Some(gpu_errors(device, "creating indexed rest basis", || {
                    // wgpu zero-initializes the unused basis columns.
                    buffer(
                        device,
                        "Zero indexed basis columns",
                        size.next_power_of_two(),
                        Usage::VERTEX,
                    )
                })?);
            }
        }
        Ok(())
    }

    fn raster_basis(&self) -> Option<&wgpu::Buffer> {
        self.basis
            .get()
            .or(self.rest_basis.as_ref().filter(|_| self.use_rest_basis))
    }

    fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: VisibilityFrame<'_>,
        ids: Option<&[u32]>,
    ) -> Result<VisibilityInputs> {
        let resident = batch.resident_instances();
        let lod = batch.lod_view().zip(batch.mesh());
        if self.camera_occlusion != batch.camera_occlusion() {
            self.resident = None;
            self.selection.invalidate();
            batch
                .camera_occlusion()
                .clone_into(&mut self.camera_occlusion);
        }
        let same_lod = match (&self.lod_key, lod) {
            (None, None) => true,
            (Some((view, mesh)), Some((next_view, next_mesh))) => {
                *view == next_view && mesh.same_allocation(next_mesh)
            }
            _ => false,
        };
        if let Some((_, view, _)) = self.resident.as_mut().filter(|(current, view, borrowed)| {
            resident.is_some_and(|incoming| {
                current.same_allocation(incoming)
                    && current.has_motion_slots() == incoming.has_motion_slots()
                    && (current.shares_static_poses(incoming)
                        || (current.motion_partition().is_none()
                            && incoming.motion_partition().is_none()))
                    && same_selection_view(incoming, *view, batch.view)
            }) && *borrowed == ids.is_some()
                && same_lod
        }) {
            let camera = if view.eye() != batch.view.eye() {
                queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&batch.view));
                *view = batch.view;
                BufferUpdate::Upload
            } else {
                BufferUpdate::Resident
            };
            let instances = if self.visible.is_empty() {
                BufferUpdate::None
            } else {
                BufferUpdate::Resident
            };
            return Ok(VisibilityInputs::Direct { instances, camera });
        }
        let previous = self.resident.take();
        let sparse = lod.is_none()
            && ids.is_none()
            && batch
                .mesh()
                .is_some_and(|mesh| mesh.wide_indices().is_some())
            && resident.is_some_and(|resident| {
                resident.motion_partition().is_some_and(|partition| {
                    partition.moving_slots().len() <= 1024.min(resident.len() / 4)
                })
            });
        if !sparse {
            self.selection.invalidate();
            self.source_slots.clear();
        }
        if sparse && self.selection.select(batch, &mut self.source_slots) {
            let changed = self
                .selection
                .patch(batch, &self.source_slots, &mut self.visible);
            let mut instances = if self.visible.is_empty() {
                BufferUpdate::None
            } else if changed.is_empty() {
                BufferUpdate::Resident
            } else {
                let buffer = self.instances.as_ref().unwrap();
                if changed.len() > 8 {
                    queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.visible));
                } else {
                    for range in changed {
                        let offset = (range.start * size_of::<VisibilityInstance>()) as u64;
                        let bytes = bytemuck::cast_slice(&self.visible[range.clone()]);
                        queue.write_buffer(buffer, offset, bytes);
                    }
                }
                BufferUpdate::Upload
            };
            if self
                .basis
                .write(device, queue, resident, Some(&self.source_slots))
                .inspect_err(|_| self.selection.invalidate())?
            {
                instances = BufferUpdate::Upload;
            }
            let old_view = previous.unwrap().1;
            let camera = if old_view.eye() != batch.view.eye() {
                queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&batch.view));
                BufferUpdate::Upload
            } else {
                BufferUpdate::Resident
            };
            self.resident = resident
                .cloned()
                .map(|resident| (resident, batch.view, false));
            return Ok(VisibilityInputs::Direct { instances, camera });
        }
        self.visible.clear();
        self.lod_key = lod.map(|(view, mesh)| (view, mesh.clone()));
        self.tiers = None;
        self.groups = None;
        if lod.is_some() {
            self.tiers = Some(self.lod_bins.partition(
                batch,
                ids,
                &mut self.visible,
                &mut self.source_slots,
            ));
        } else if resident.is_some_and(|resident| {
            resident.has_motion_slots() || !resident.group_ends().is_empty()
        }) {
            if !sparse {
                if let Some(ids) = ids {
                    self.source_slots.extend_from_slice(ids);
                } else {
                    batch.select_camera(&mut self.source_slots);
                }
            }
            self.visible.extend(
                self.source_slots
                    .iter()
                    .map(|&id| *batch.instance(id as usize)),
            );
            self.groups =
                resident.and_then(|resident| resident.group_ranges(Some(&self.source_slots)));
        } else if let Some(ids) = ids {
            self.visible
                .extend(ids.iter().map(|&id| *batch.instance(id as usize)));
        } else {
            batch
                .view
                .select_instances(batch.instances(), &mut self.visible);
        }
        let bytes = bytemuck::cast_slice(&self.visible);
        if !bytes.is_empty() {
            let size = bytes.len() as u64;
            if self
                .instances
                .as_ref()
                .is_none_or(|instances| instances.size() < size)
            {
                let created = gpu_errors(device, "creating CPU visibility instances", || {
                    buffer(
                        device,
                        "CPU visibility instances",
                        size,
                        Usage::VERTEX | Usage::COPY_DST,
                    )
                });
                self.instances = Some(created.inspect_err(|_| self.selection.invalidate())?);
            }
            queue.write_buffer(self.instances.as_ref().unwrap(), 0, bytes);
        }
        self.basis
            .write(device, queue, resident, Some(&self.source_slots))
            .inspect_err(|_| self.selection.invalidate())?;
        queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&batch.view));
        self.resident = resident
            .cloned()
            .map(|resident| (resident, batch.view, ids.is_some()));
        let instances = if bytes.is_empty() {
            BufferUpdate::None
        } else {
            BufferUpdate::Upload
        };
        Ok(VisibilityInputs::Direct {
            instances,
            camera: BufferUpdate::Upload,
        })
    }
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    bindings: wgpu::BindGroup,
    format: wgpu::TextureFormat,
    samples: u32,
}

impl Pipeline {
    fn prepare(
        slot: &mut Option<Self>,
        device: &wgpu::Device,
        (format, samples): (wgpu::TextureFormat, u32),
        (view, storage): DrawBuffers<'_>,
    ) -> Result<()> {
        if slot
            .as_ref()
            .is_some_and(|current| current.format == format && current.samples == samples)
        {
            return Ok(());
        }
        *slot = Some(gpu_errors(
            device,
            "creating wgpu visibility draw pipeline",
            || {
                let source = if storage.is_some() {
                    concat!(
                        include_str!("../shaders/visibility/draw.wgsl"),
                        include_str!("../shaders/visibility/indirect.wgsl")
                    )
                } else {
                    concat!(
                        include_str!("../shaders/visibility/draw.wgsl"),
                        include_str!("../shaders/visibility/direct.wgsl")
                    )
                };
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Visibility draw shader"),
                    source: wgpu::ShaderSource::Wgsl(source.into()),
                });
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("Visibility draw pipeline"),
                    layout: None,
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vertex"),
                        compilation_options: Default::default(),
                        buffers: &INDEXED_PLAIN_BUFFERS[..if storage.is_some() { 1 } else { 2 }],
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Greater),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fragment"),
                        compilation_options: Default::default(),
                        targets: &[Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                let layout = pipeline.get_bind_group_layout(0);
                let bindings = match storage {
                    Some([instances, visible]) => bind(device, &layout, [view, instances, visible]),
                    None => bind(device, &layout, [view]),
                };
                Self {
                    pipeline,
                    bindings,
                    format,
                    samples,
                }
            },
        )?);
        Ok(())
    }

    fn bind(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
    }
}

pub(super) fn index_count(batch: VisibilityFrame<'_>) -> usize {
    batch
        .mesh()
        .map_or(VISIBILITY_INDICES.len(), VisibilityMesh::index_count)
}

fn is_grouped(batch: VisibilityFrame<'_>) -> bool {
    batch
        .mesh()
        .is_some_and(|mesh| !mesh.draw_group_ends().is_empty())
}

pub(super) fn has_solid_ranges(draws: &[Draw]) -> bool {
    draws.is_empty() || draws.iter().any(|draw| draw.alpha != AlphaMode::Blend)
}

fn buffer(device: &wgpu::Device, label: &str, size: u64, usage: Usage) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

fn bind<const N: usize>(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffers: [&wgpu::Buffer; N],
) -> wgpu::BindGroup {
    let mut binding = 0;
    let entries = buffers.map(|buffer| {
        let entry = wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        };
        binding += 1;
        entry
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Visibility shader bindings"),
        layout,
        entries: &entries,
    })
}
