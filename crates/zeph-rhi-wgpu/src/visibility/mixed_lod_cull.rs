use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{
    BufferUpdate, Draw, MAX_VISIBILITY_MESH_GROUPS, ResidentVisibilityInstances, VisibilityFrame,
    VisibilityMesh,
};

use super::{
    buffer,
    cull::WORKGROUP_SIZE,
    lod_cull::{LodProjection, bind_cull_buffers},
    translation::TranslationFill,
};
use crate::gpu_errors;

const LEVELS: usize = 4;
pub(crate) const FUSED_TRANSLATION_STORAGE_BUFFERS: u32 = 6;
const _: () = assert!(MAX_VISIBILITY_MESH_GROUPS == 32);

pub(super) fn supported(device: &wgpu::Device) -> bool {
    super::lod_cull::supported(device)
        && device.limits().max_uniform_buffer_binding_size >= size_of::<MixedLodView>() as u64
}

#[derive(Pod, Zeroable, Clone, Copy)]
#[repr(C)]
struct MeshLods {
    // Source start and end, visible buffer start, first indirect argument.
    bins: [u32; 4],
    // Level count, first and last draw, exclusive indirect argument end.
    draws: [u32; 4],
    errors: [f32; LEVELS],
}

#[derive(Pod, Zeroable, Clone, Copy)]
#[repr(C)]
pub(crate) struct MixedLodView {
    projection: LodProjection,
    params: [u32; 4],
    groups: [MeshLods; MAX_VISIBILITY_MESH_GROUPS],
}

impl MixedLodView {
    fn new(batch: VisibilityFrame<'_>) -> Self {
        let mesh = batch.mesh().unwrap();
        let draw_ends = mesh.draw_group_ends();
        let slot_ends = batch.resident_instances().unwrap().group_ends();
        let view = batch.lod_view().unwrap();
        let extent = view.extent();
        let mut data = Self {
            projection: LodProjection::new(view),
            params: [
                batch.instance_count() as u32,
                draw_ends.len() as u32,
                extent.width,
                extent.height,
            ],
            groups: [MeshLods::zeroed(); MAX_VISIBILITY_MESH_GROUPS],
        };
        let (mut slot_start, mut draw_start, mut bin_start, mut arg_start) = (0, 0, 0, 0);
        for (group, (&slot_end, &draw_end)) in slot_ends.iter().zip(draw_ends).enumerate() {
            let errors = mesh.lod_errors_for_group(group);
            let levels = errors.len() as u32 + 1;
            let arg_end = arg_start + (draw_end - draw_start) * levels;
            let mut rows = MeshLods {
                bins: [slot_start, slot_end, bin_start, arg_start],
                draws: [levels, draw_start, draw_end, arg_end],
                errors: [0.0; LEVELS],
            };
            rows.errors[1..]
                .iter_mut()
                .zip(errors)
                .for_each(|(out, error)| *out = error);
            data.groups[group] = rows;
            bin_start += (slot_end - slot_start) * levels;
            slot_start = slot_end;
            draw_start = draw_end;
            arg_start = arg_end;
        }
        data
    }

    fn groups(&self) -> &[MeshLods] {
        &self.groups[..self.params[1] as usize]
    }

    pub(super) fn draw_arguments(&self, draw: usize) -> (u32, u32) {
        let groups = self.groups();
        let group = &groups[groups.partition_point(|group| group.draws[2] <= draw as u32)];
        let [levels, first, ..] = group.draws;
        (group.bins[3] + (draw as u32 - first) * levels, levels)
    }
}

pub(super) struct MixedLodCull {
    shader: wgpu::ShaderModule,
    cull: wgpu::ComputePipeline,
    finalize: wgpu::ComputePipeline,
    cull_bindings: wgpu::BindGroup,
    translated: Option<TranslatedCull>,
    view: wgpu::Buffer,
    counters: wgpu::Buffer,
    prior_tiers: wgpu::Buffer,
    pub(super) visible: wgpu::Buffer,
    data: Option<MixedLodView>,
    draws: Option<LodDraws>,
    previous: Option<(VisibilityMesh, ResidentVisibilityInstances)>,
    reset_tiers: bool,
}

struct TranslatedCull {
    pipeline: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
}

struct LodDraws {
    arguments: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    parameters: Vec<[u32; 5]>,
}

impl MixedLodCull {
    pub(super) fn new(
        device: &wgpu::Device,
        camera: &wgpu::Buffer,
        instances: &wgpu::Buffer,
        capacity: usize,
    ) -> Self {
        let view = buffer(
            device,
            "Mixed visibility LOD view",
            size_of::<MixedLodView>() as u64,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let counters = buffer(
            device,
            "Mixed visibility LOD counters",
            (MAX_VISIBILITY_MESH_GROUPS * LEVELS * size_of::<u32>()) as u64,
            Usage::STORAGE | Usage::COPY_DST,
        );
        let prior_tiers = buffer(
            device,
            "Previous mixed visibility LOD tiers",
            (capacity * size_of::<u32>()) as u64,
            Usage::STORAGE | Usage::COPY_DST,
        );
        let visible = buffer(
            device,
            "Visible instance IDs by mesh and LOD",
            (capacity * LEVELS * size_of::<u32>()) as u64,
            Usage::STORAGE,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Mixed visibility LOD shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../../shaders/visibility/cull.wgsl"),
                    include_str!("../../shaders/visibility/lod_selection.wgsl"),
                    include_str!("../../shaders/visibility/mixed_lod_cull.wgsl"),
                    include_str!("../../shaders/visibility/mixed_lod_translation.wgsl"),
                )
                .into(),
            ),
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let cull = pipeline("cull_mixed_lods");
        let finalize = pipeline("finalize_mixed_lod_draws");
        let cull_bindings = bind_cull_buffers(
            device,
            &cull,
            [
                (0, camera),
                (2, instances),
                (3, &visible),
                (6, &view),
                (7, &counters),
                (8, &prior_tiers),
            ],
        );
        Self {
            shader,
            cull,
            finalize,
            cull_bindings,
            translated: None,
            view,
            counters,
            prior_tiers,
            visible,
            data: None,
            draws: None,
            previous: None,
            reset_tiers: true,
        }
    }

    pub(super) fn arguments(&self) -> (&wgpu::Buffer, &MixedLodView) {
        (
            &self.draws.as_ref().unwrap().arguments,
            self.data.as_ref().unwrap(),
        )
    }

    pub(super) fn prepare_translation(
        &mut self,
        device: &wgpu::Device,
        camera: &wgpu::Buffer,
        instances: &wgpu::Buffer,
        translation: &TranslationFill,
    ) -> Result<()> {
        let limits = device.limits();
        if self.translated.is_some()
            || limits.max_storage_buffers_per_shader_stage < FUSED_TRANSLATION_STORAGE_BUFFERS
            || limits.max_uniform_buffers_per_shader_stage < 3
            || limits.max_bindings_per_bind_group <= 12
        {
            return Ok(());
        }
        let [parameters, base, signs] = translation.inputs();
        self.translated = Some(gpu_errors(
            device,
            "creating fused mixed LOD culler",
            || {
                let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("Translate and cull mixed visibility LODs"),
                    layout: None,
                    module: &self.shader,
                    entry_point: Some("translate_and_cull_mixed_lods"),
                    compilation_options: Default::default(),
                    cache: None,
                });
                let bindings = bind_cull_buffers(
                    device,
                    &pipeline,
                    [
                        (0, camera),
                        (3, &self.visible),
                        (6, &self.view),
                        (7, &self.counters),
                        (8, &self.prior_tiers),
                        (9, parameters),
                        (10, base),
                        (11, signs),
                        (12, instances),
                    ],
                );
                TranslatedCull { pipeline, bindings }
            },
        )?);
        Ok(())
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: VisibilityFrame<'_>,
        draws: &[Draw],
        aggregate: &wgpu::Buffer,
    ) -> Result<BufferUpdate> {
        let data = MixedLodView::new(batch);
        queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&data));
        self.data = Some(data);
        let mesh = batch.mesh().unwrap();
        let resident = batch.resident_instances().unwrap();
        self.reset_tiers = !self.previous.as_ref().is_some_and(|(previous, slots)| {
            previous.same_allocation(mesh)
                && (slots.same_allocation(resident) || slots.same_motion_slots(resident))
        });
        self.previous = Some((mesh.clone(), resident.clone()));

        let ranges = draws.iter().enumerate().flat_map(|(index, draw)| {
            let group = data.groups[mesh.draw_group(index)];
            let [start, end, bin_start, _] = group.bins;
            (0..group.draws[0]).map(move |tier| {
                let base = draw.first_vertex..draw.first_vertex + draw.vertex_count;
                let indices = mesh.lod_index_range(tier as usize, index, base);
                [
                    indices.end - indices.start,
                    0,
                    indices.start,
                    0,
                    bin_start + tier * (end - start),
                ]
            })
        });
        let count = data.groups().last().unwrap().draws[3] as usize;
        if let Some(draws) = &mut self.draws
            && draws.parameters.len() == count
        {
            if draws.parameters.iter().copied().eq(ranges.clone()) {
                return Ok(BufferUpdate::Resident);
            }
            draws
                .parameters
                .iter_mut()
                .zip(ranges)
                .for_each(|(slot, args)| *slot = args);
            queue.write_buffer(&draws.arguments, 0, bytemuck::cast_slice(&draws.parameters));
        } else {
            let parameters = ranges.collect::<Vec<_>>();
            self.draws = Some(gpu_errors(
                device,
                "creating mixed visibility LOD draws",
                || {
                    let arguments = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Mixed visibility LOD indirect draws"),
                        contents: bytemuck::cast_slice(&parameters),
                        usage: Usage::STORAGE | Usage::INDIRECT | Usage::COPY_DST,
                    });
                    let bindings = bind_cull_buffers(
                        device,
                        &self.finalize,
                        [
                            (4, aggregate),
                            (5, &arguments),
                            (6, &self.view),
                            (7, &self.counters),
                        ],
                    );
                    LodDraws {
                        arguments,
                        bindings,
                        parameters,
                    }
                },
            )?);
        }
        Ok(BufferUpdate::Upload)
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        candidates: usize,
        reset_tiers: bool,
        translation: Option<&TranslationFill>,
        timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let draws = self.draws.as_ref().unwrap();
        encoder.clear_buffer(&self.counters, 0, None);
        if reset_tiers || self.reset_tiers {
            encoder.clear_buffer(&self.prior_tiers, 0, None);
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Frustum visibility by mesh and LOD"),
            timestamp_writes,
        });
        if candidates > 0 {
            if let (Some(_), Some(translated)) = (translation, &self.translated) {
                pass.set_pipeline(&translated.pipeline);
                pass.set_bind_group(0, &translated.bindings, &[]);
            } else {
                if let Some(translation) = translation {
                    translation.dispatch(&mut pass, candidates);
                }
                pass.set_pipeline(&self.cull);
                pass.set_bind_group(0, &self.cull_bindings, &[]);
            }
            pass.dispatch_workgroups((candidates as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
        }
        pass.set_pipeline(&self.finalize);
        pass.set_bind_group(0, &draws.bindings, &[]);
        pass.dispatch_workgroups(
            (draws.parameters.len() as u32).div_ceil(WORKGROUP_SIZE),
            1,
            1,
        );
    }
}
