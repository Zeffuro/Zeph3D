use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{
    BufferUpdate, Draw, ResidentVisibilityInstances, VISIBILITY_INDICES, VisibilityFrame,
    VisibilityInputs, VisibilityInstance, VisibilityView,
};

use crate::gpu_errors;

use super::{
    authored_cull::{self, AuthoredCull},
    bind, buffer, index_count,
    indexed_hdr::IndexedIndirectRanges,
    is_grouped,
    lod_cull::{LodCull, level_count},
    mixed_cull::MixedCull,
    mixed_lod_cull::MixedLodCull,
    stable::StableCull,
    translation::TranslationFill,
};

pub(super) const WORKGROUP_SIZE: u32 = 64;
pub(crate) const DRAW_BYTES: u64 = size_of::<[u32; 5]>() as u64;
pub(crate) const MAX_PROBE_INSTANCES: usize = 1_000_000;
const SMALL_MIXED_LOD_UPLOAD_BYTES: usize = 8 * 1024;

pub(crate) fn capacity(adapter: &wgpu::Adapter, device: &wgpu::Device) -> usize {
    use wgpu::DownlevelFlags as Flags;

    let flags = Flags::COMPUTE_SHADERS | Flags::VERTEX_STORAGE | Flags::INDIRECT_EXECUTION;
    let limits = device.limits();
    if !adapter.get_downlevel_capabilities().flags.contains(flags)
        || limits.max_storage_buffers_per_shader_stage < 3
        || limits.max_compute_workgroup_size_x < WORKGROUP_SIZE
        || limits.max_compute_invocations_per_workgroup < WORKGROUP_SIZE
    {
        return 0;
    }
    limit(&limits)
}

fn limit(limits: &wgpu::Limits) -> usize {
    let bytes = limits
        .max_buffer_size
        .min(limits.max_storage_buffer_binding_size);
    let invocations =
        u64::from(limits.max_compute_workgroups_per_dimension) * u64::from(WORKGROUP_SIZE);
    (MAX_PROBE_INSTANCES as u64)
        .min(bytes / size_of::<VisibilityInstance>() as u64)
        .min(invocations) as usize
}

pub(crate) fn supports_draw_count(device: &wgpu::Device, count: usize) -> bool {
    if count <= 1 {
        return true;
    }
    let limits = device.limits();
    count as u64 * DRAW_BYTES
        <= limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size)
        && (count as u32).div_ceil(WORKGROUP_SIZE) <= limits.max_compute_workgroups_per_dimension
}

pub(crate) struct Culler {
    pipeline: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
    material_pipeline: Option<wgpu::ComputePipeline>,
    material_draws: Option<MaterialDraws>,
    view: wgpu::Buffer,
    counts: wgpu::Buffer,
    instances: wgpu::Buffer,
    pub(crate) visible: wgpu::Buffer,
    pub(crate) indirect: wgpu::Buffer,
    capacity: usize,
    resident: Option<ResidentVisibilityInstances>,
    index_count: u32,
    lod: Option<LodCull>,
    levels: usize,
    reset_tiers: bool,
    mixed: Option<MixedCull>,
    authored: AuthoredCull,
    authored_active: bool,
    mixed_lods: Option<Box<MixedLodCull>>,
    mixed_active: bool,
    stable: Option<StableCull>,
    stable_active: bool,
    translation: Option<TranslationFill>,
    translation_pending: AtomicBool,
}

pub(crate) enum InstanceUpdate {
    Dense(BufferUpdate),
    Span,
    Translated(BufferUpdate),
}

impl InstanceUpdate {
    pub(super) fn camera(
        self,
        index_count_uploaded: bool,
        ranges: BufferUpdate,
    ) -> VisibilityInputs {
        let instances = match self {
            Self::Dense(update) => update,
            Self::Span => BufferUpdate::Upload,
            Self::Translated(source) => {
                return VisibilityInputs::TranslatedIndirect {
                    source,
                    index_count_uploaded,
                    ranges,
                };
            }
        };
        VisibilityInputs::Indirect {
            instances,
            index_count_uploaded,
            ranges,
        }
    }
}

pub(crate) struct UploadDiagnostic {
    pub force_dense: bool,
    pub sample: Option<(Duration, &'static str)>,
}

impl Culler {
    pub(crate) fn new(device: &wgpu::Device, capacity: usize) -> Result<Self> {
        ensure!(
            capacity > 0 && capacity <= limit(&device.limits()),
            "visibility capacity exceeds wgpu buffer or dispatch limits"
        );
        let instance_bytes = (capacity * size_of::<VisibilityInstance>()) as u64;
        let view = buffer(
            device,
            "Visibility camera",
            size_of::<VisibilityView>() as u64,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let counts = buffer(
            device,
            "Visibility instance count",
            16,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let instance_usage = Usage::STORAGE | Usage::COPY_DST | Usage::VERTEX;
        #[cfg(test)]
        let instance_usage = instance_usage | Usage::COPY_SRC;
        let instances = buffer(
            device,
            "Visibility instances",
            instance_bytes,
            instance_usage,
        );
        let visible = buffer(
            device,
            "Visible instance IDs",
            (capacity * size_of::<u32>()) as u64,
            Usage::STORAGE | Usage::COPY_SRC | Usage::VERTEX,
        );
        let index_count = VISIBILITY_INDICES.len() as u32;
        let indirect = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Visibility indirect draw"),
            contents: bytemuck::cast_slice(&[index_count, 0, 0, 0, 0]),
            usage: Usage::STORAGE | Usage::INDIRECT | Usage::COPY_SRC | Usage::COPY_DST,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Frustum visibility shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../shaders/visibility/cull.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Frustum visibility pass"),
            layout: None,
            module: &shader,
            entry_point: Some("cull"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bindings = bind(
            device,
            &pipeline.get_bind_group_layout(0),
            [&view, &counts, &instances, &visible, &indirect],
        );
        Ok(Self {
            pipeline,
            bindings,
            material_pipeline: None,
            material_draws: None,
            view,
            counts,
            instances,
            visible,
            indirect,
            capacity,
            resident: None,
            index_count,
            lod: None,
            levels: 1,
            reset_tiers: false,
            mixed: None,
            authored: AuthoredCull::default(),
            authored_active: false,
            mixed_lods: None,
            mixed_active: false,
            stable: None,
            stable_active: false,
            translation: None,
            translation_pending: AtomicBool::new(false),
        })
    }

    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }

    pub(super) fn draw_buffers(&self) -> (&wgpu::Buffer, [&wgpu::Buffer; 2]) {
        let visible = if self.levels > 1 && self.mixed_active {
            &self.mixed_lods.as_ref().unwrap().visible
        } else if self.levels > 1 {
            &self.lod.as_ref().unwrap().visible
        } else {
            &self.visible
        };
        (&self.view, [&self.instances, visible])
    }

    pub(super) fn invalidate_lods(&mut self) {
        self.levels = 1;
    }

    pub(super) fn prepare_lod_draws(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: VisibilityFrame<'_>,
        draws: &[Draw],
    ) -> Result<BufferUpdate> {
        if self.lod.is_none() {
            self.lod = Some(gpu_errors(
                device,
                "creating visibility LOD culler",
                || LodCull::new(device, &self.view, &self.instances, self.capacity),
            )?);
        }
        self.lod.as_mut().unwrap().prepare(
            device,
            queue,
            batch,
            draws,
            &self.indirect,
            self.capacity,
        )
    }

    pub(super) fn prepare_group_draws(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: VisibilityFrame<'_>,
        draws: &[Draw],
    ) -> Result<BufferUpdate> {
        if self.authored_active {
            let buffers = [&self.view, &self.instances, &self.visible, &self.indirect];
            return self.authored.prepare(device, batch, draws, buffers);
        }
        if self.levels > 1 {
            if self.mixed_lods.is_none() {
                self.mixed_lods = Some(Box::new(gpu_errors(
                    device,
                    "creating mixed mesh visibility LOD culler",
                    || MixedLodCull::new(device, &self.view, &self.instances, self.capacity),
                )?));
            }
            let mixed_lods = self.mixed_lods.as_mut().unwrap();
            if let Some(translation) = &self.translation
                && self.translation_pending.load(Ordering::Relaxed)
            {
                mixed_lods.prepare_translation(device, &self.view, &self.instances, translation)?;
            }
            return mixed_lods.prepare(device, queue, batch, draws, &self.indirect);
        }
        if self.mixed.is_none() {
            self.mixed = Some(gpu_errors(
                device,
                "creating mixed mesh visibility culler",
                || MixedCull::new(device, &self.view, &self.instances, &self.visible),
            )?);
        }
        self.mixed
            .as_mut()
            .unwrap()
            .prepare(device, queue, batch, draws, &self.indirect)
    }

    pub(super) fn prepare_draws(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[Draw],
    ) -> Result<BufferUpdate> {
        if draws.len() <= 1 {
            return Ok(BufferUpdate::None);
        }
        let parameters = |draw: &Draw| [draw.vertex_count, 0, draw.first_vertex, 0, 0];
        if let Some(material_draws) = &mut self.material_draws
            && material_draws.parameters.len() == draws.len()
        {
            if !material_draws
                .parameters
                .iter()
                .copied()
                .eq(draws.iter().map(parameters))
            {
                for (args, draw) in material_draws.parameters.iter_mut().zip(draws) {
                    *args = parameters(draw);
                }
                queue.write_buffer(
                    &material_draws.indirect,
                    0,
                    bytemuck::cast_slice(&material_draws.parameters),
                );
                return Ok(BufferUpdate::Upload);
            }
            return Ok(BufferUpdate::Resident);
        }
        if self.material_pipeline.is_none() {
            self.material_pipeline = Some(gpu_errors(
                device,
                "creating visibility material count pipeline",
                || {
                    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("Visibility material count shader"),
                        source: wgpu::ShaderSource::Wgsl(
                            include_str!("../../shaders/visibility/cull.wgsl").into(),
                        ),
                    });
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some("Visibility material count finalize"),
                        layout: None,
                        module: &shader,
                        entry_point: Some("finalize_material_draws"),
                        compilation_options: Default::default(),
                        cache: None,
                    })
                },
            )?);
        }
        let pipeline = self.material_pipeline.as_ref().unwrap();
        let parameters = draws.iter().map(parameters).collect::<Vec<_>>();
        self.material_draws = Some(gpu_errors(
            device,
            "creating visibility material draws",
            || {
                let indirect = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Visibility material indirect draws"),
                    contents: bytemuck::cast_slice(&parameters),
                    usage: Usage::STORAGE | Usage::INDIRECT | Usage::COPY_DST,
                });
                let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Visibility material count bindings"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: self.indirect.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: indirect.as_entire_binding(),
                        },
                    ],
                });
                MaterialDraws {
                    indirect,
                    bindings,
                    parameters,
                }
            },
        )?);
        Ok(BufferUpdate::Upload)
    }

    pub(super) fn material_indirect(
        &self,
        draw_count: usize,
    ) -> (&wgpu::Buffer, IndexedIndirectRanges<'_>) {
        if self.authored_active {
            let ranges = self.authored.counted().map_or(
                IndexedIndirectRanges::Uniform(1),
                IndexedIndirectRanges::Counted,
            );
            (self.authored.arguments(), ranges)
        } else if self.mixed_active && self.levels > 1 {
            let (arguments, data) = self.mixed_lods.as_ref().unwrap().arguments();
            (arguments, IndexedIndirectRanges::MixedLods(data))
        } else if self.mixed_active {
            (
                self.mixed.as_ref().unwrap().arguments(),
                IndexedIndirectRanges::Uniform(1),
            )
        } else if self.levels > 1 {
            (
                self.lod.as_ref().unwrap().arguments(),
                IndexedIndirectRanges::Uniform(self.levels as u32),
            )
        } else if draw_count <= 1 {
            (&self.indirect, IndexedIndirectRanges::Uniform(1))
        } else {
            (
                &self.material_draws.as_ref().unwrap().indirect,
                IndexedIndirectRanges::Uniform(1),
            )
        }
    }

    pub(crate) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: VisibilityFrame<'_>,
        classify_draws: bool,
        diagnostic: Option<&mut UploadDiagnostic>,
    ) -> Result<(InstanceUpdate, bool)> {
        let count = batch.instance_count();
        assert!(count <= self.capacity);
        queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&batch.view));
        let levels = if classify_draws {
            level_count(batch)
        } else {
            1
        };
        let mixed = classify_draws && is_grouped(batch);
        self.reset_tiers = self.levels != levels || self.mixed_active != mixed;
        self.levels = levels;
        self.mixed_active = mixed;
        self.authored_active = mixed && authored_cull::wide(batch);
        if levels == 1 && !self.mixed_active {
            queue.write_buffer(
                &self.counts,
                0,
                bytemuck::cast_slice(&[count as u32, 0, 0, 0]),
            );
        }
        let resident = batch.resident_instances();
        self.stable_active = classify_draws
            && levels == 1
            && !mixed
            && resident.is_some_and(ResidentVisibilityInstances::has_motion_slots);
        if self.stable_active && self.stable.is_none() {
            self.stable = Some(gpu_errors(
                device,
                "creating stable visibility cull",
                || {
                    StableCull::new(
                        device,
                        self.capacity,
                        &self.view,
                        &self.counts,
                        &self.instances,
                        &self.visible,
                        &self.indirect,
                    )
                },
            )?);
        }
        // A small mixed LOD upload costs less than dispatching a separate fill.
        let small_mixed_lods = mixed
            && levels > 1
            && count * size_of::<VisibilityInstance>() <= SMALL_MIXED_LOD_UPLOAD_BYTES;
        let force_dense = diagnostic.as_ref().is_some_and(|d| d.force_dense);
        let allow_translation = classify_draws && !small_mixed_lods && !force_dense;
        let upload_started = diagnostic.as_ref().map(|_| Instant::now());
        let instances_update = self.write_instances(
            device,
            queue,
            batch,
            resident,
            allow_translation,
            force_dense,
        )?;
        if let Some((diagnostic, upload_started)) = diagnostic.zip(upload_started) {
            let mode = match instances_update {
                InstanceUpdate::Dense(BufferUpdate::Upload) => "dense",
                InstanceUpdate::Span => "span",
                InstanceUpdate::Translated(_) => "translated",
                InstanceUpdate::Dense(_) => "reuse_or_empty",
            };
            diagnostic.sample = Some((upload_started.elapsed(), mode));
        }
        let index_count = index_count(batch) as u32;
        let index_count_uploaded = self.index_count != index_count;
        if index_count_uploaded {
            queue.write_buffer(&self.indirect, 0, bytemuck::bytes_of(&index_count));
            self.index_count = index_count;
        }
        Ok((instances_update, index_count_uploaded))
    }

    fn write_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: VisibilityFrame<'_>,
        resident: Option<&ResidentVisibilityInstances>,
        allow_translation: bool,
        force_dense: bool,
    ) -> Result<InstanceUpdate> {
        if batch.instance_count() == 0 {
            if self.translation_pending.swap(false, Ordering::Relaxed) {
                self.resident = None;
            }
            return Ok(InstanceUpdate::Dense(BufferUpdate::None));
        }
        if !self.translation_pending.load(Ordering::Relaxed)
            && let Some((current, incoming)) = self.resident.as_ref().zip(resident)
        {
            if same_snapshot(current, incoming) {
                return Ok(InstanceUpdate::Dense(BufferUpdate::Resident));
            }
            if !force_dense && write_pose_patch(queue, &self.instances, current, incoming) {
                self.resident = Some(incoming.clone());
                return Ok(InstanceUpdate::Span);
            }
        }
        let update = if let Some((source, displacement)) = resident
            .filter(|_| allow_translation)
            .and_then(ResidentVisibilityInstances::translation)
        {
            if self.translation.is_none() {
                self.translation = Some(gpu_errors(
                    device,
                    "creating visibility translation fill",
                    || TranslationFill::new(device, &self.instances, self.capacity),
                )?);
            }
            let source = self
                .translation
                .as_mut()
                .unwrap()
                .prepare(queue, source, displacement);
            self.translation_pending.store(true, Ordering::Relaxed);
            InstanceUpdate::Translated(source)
        } else {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(batch.instances()));
            self.translation_pending.store(false, Ordering::Relaxed);
            InstanceUpdate::Dense(BufferUpdate::Upload)
        };
        self.resident = resident.cloned();
        Ok(update)
    }

    pub(super) fn commit_candidate_fill(&self) {
        self.translation_pending.store(false, Ordering::Relaxed);
    }

    pub(crate) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        count: usize,
        draw_count: usize,
        mut timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let translation = self
            .translation
            .as_ref()
            .filter(|_| self.translation_pending.load(Ordering::Relaxed));
        if self.mixed_active && self.levels > 1 {
            self.mixed_lods.as_ref().unwrap().encode(
                encoder,
                count,
                self.reset_tiers,
                translation,
                timestamp_writes,
            );
            return;
        }
        if let Some(translation) = translation {
            let beginning =
                timestamp_writes
                    .as_mut()
                    .map(|writes| wgpu::ComputePassTimestampWrites {
                        query_set: writes.query_set,
                        beginning_of_pass_write_index: writes.beginning_of_pass_write_index.take(),
                        end_of_pass_write_index: None,
                    });
            translation.encode(encoder, count, beginning);
        }
        if self.authored_active {
            self.authored
                .encode(encoder, &self.indirect, timestamp_writes);
            return;
        }
        if self.mixed_active {
            self.mixed
                .as_ref()
                .unwrap()
                .encode(encoder, count, timestamp_writes);
            return;
        }
        if self.levels > 1 {
            self.lod
                .as_ref()
                .unwrap()
                .encode(encoder, count, self.reset_tiers, timestamp_writes);
            return;
        }
        // Reset only the count owned by the compute pass, including empty batches.
        encoder.clear_buffer(&self.indirect, 4, Some(4));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Frustum visibility"),
            timestamp_writes,
        });
        if count > 0 {
            let blocks = (count as u32).div_ceil(WORKGROUP_SIZE);
            if let Some(stable) = self.stable.as_ref().filter(|_| self.stable_active) {
                stable.encode(&mut pass, blocks);
            } else {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bindings, &[]);
                pass.dispatch_workgroups(blocks, 1, 1);
            }
        }
        if draw_count > 1 {
            pass.set_pipeline(self.material_pipeline.as_ref().unwrap());
            pass.set_bind_group(0, &self.material_draws.as_ref().unwrap().bindings, &[]);
            pass.dispatch_workgroups((draw_count as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
        }
    }
}

fn write_pose_patch(
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    current: &ResidentVisibilityInstances,
    incoming: &ResidentVisibilityInstances,
) -> bool {
    const STRIDE: usize = size_of::<VisibilityInstance>();
    let Some((first, mut poses)) = incoming.pose_patch_from(current) else {
        return false;
    };
    // Scattered edits can cover most of the buffer even with a short edit list.
    if poses.len() > incoming.len() / 4 {
        return false;
    }
    let offset = (first * STRIDE) as u64;
    if poses.len() == 1 {
        queue.write_buffer(buffer, offset, bytemuck::bytes_of(poses.next().unwrap()));
        return true;
    }
    let size = wgpu::BufferSize::new((poses.len() * STRIDE) as u64).unwrap();
    let Some(mut staging) = queue.write_buffer_with(buffer, offset, size) else {
        return false;
    };
    let (slots, _) = staging.slice(..).into_chunks::<STRIDE>();
    for (slot, &pose) in slots.into_iter().zip(poses) {
        slot.write(bytemuck::cast(pose));
    }
    true
}

fn same_snapshot(
    current: &ResidentVisibilityInstances,
    incoming: &ResidentVisibilityInstances,
) -> bool {
    current.same_allocation(incoming)
        || current
            .translation()
            .zip(incoming.translation())
            .is_some_and(|((source, offset), (next_source, next_offset))| {
                source.same_allocation(next_source)
                    && offset.map(f32::to_bits) == next_offset.map(f32::to_bits)
            })
}

struct MaterialDraws {
    indirect: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    parameters: Vec<[u32; 5]>,
}
