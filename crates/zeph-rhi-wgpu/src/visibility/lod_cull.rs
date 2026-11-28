use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{BufferUpdate, Draw, VisibilityFrame, VisibilityLodView};

use super::{buffer, cull::WORKGROUP_SIZE, index_count};
use crate::gpu_errors;

pub(in crate::visibility) fn level_count(batch: VisibilityFrame<'_>) -> usize {
    batch
        .lod_view()
        .map_or(1, |_| batch.mesh().unwrap().lod_level_count())
}

pub(super) fn supported(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE)
        && device.limits().max_storage_buffers_per_shader_stage >= 4
        && device.limits().max_bindings_per_bind_group > 8
}

#[derive(Pod, Zeroable, Clone, Copy)]
#[repr(C)]
pub(super) struct LodProjection {
    rows: [[f32; 4]; 3],
    reach: [f32; 4],
    norms: [f32; 4],
}

impl LodProjection {
    pub(super) fn new(view: VisibilityLodView) -> Self {
        let clip = view.clip_from_world();
        let rows = [0, 1, 3].map(|i| std::array::from_fn(|j| clip[j][i]));
        let mut reach = [0.; 4];
        let mut norms = [0.; 4];
        for (i, [x, y, z, _]) in rows.iter().copied().enumerate() {
            reach[i] = x.abs() + y.abs() + z.abs();
            norms[i] = (x * x + y * y + z * z).sqrt();
        }
        Self { rows, reach, norms }
    }
}

#[derive(Pod, Zeroable, Clone, Copy)]
#[repr(C)]
struct LodView {
    projection: LodProjection,
    errors: [f32; 4],
    params: [u32; 4],
}

impl LodView {
    fn new(batch: VisibilityFrame<'_>, levels: usize) -> Self {
        let view = batch.lod_view().unwrap();
        let extent = view.extent();
        let mut errors = [0.; 4];
        for (out, error) in errors[1..]
            .iter_mut()
            .zip(batch.mesh().unwrap().lod_errors())
        {
            *out = error;
        }
        Self {
            projection: LodProjection::new(view),
            errors,
            params: [
                batch.instance_count() as u32,
                levels as u32,
                extent.width,
                extent.height,
            ],
        }
    }
}

pub(super) struct LodCull {
    cull: wgpu::ComputePipeline,
    finalize: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
    view: wgpu::Buffer,
    counters: wgpu::Buffer,
    prior_tiers: wgpu::Buffer,
    pub(super) visible: wgpu::Buffer,
    draws: Option<LodDraws>,
}

impl LodCull {
    pub(super) fn new(
        device: &wgpu::Device,
        camera: &wgpu::Buffer,
        instances: &wgpu::Buffer,
        capacity: usize,
    ) -> Self {
        let view = buffer(
            device,
            "Visibility LOD view",
            size_of::<LodView>() as u64,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let counters = buffer(
            device,
            "Visibility LOD counters",
            16,
            Usage::STORAGE | Usage::COPY_DST,
        );
        let prior_tiers = buffer(
            device,
            "Visibility previous LOD tiers",
            capacity as u64 * 4,
            Usage::STORAGE | Usage::COPY_DST,
        );
        let visible = buffer(
            device,
            "Visible instance IDs by LOD",
            (capacity * 4) as u64 * 4,
            Usage::STORAGE | Usage::COPY_SRC,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Visibility LOD shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../../shaders/visibility/cull.wgsl"),
                    include_str!("../../shaders/visibility/lod_selection.wgsl"),
                    include_str!("../../shaders/visibility/lod_cull.wgsl"),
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
        let cull = pipeline("cull_lods");
        let finalize = pipeline("finalize_lod_draws");
        let bindings = bind_cull_buffers(
            device,
            &cull,
            [
                (0, camera),
                (2, instances),
                (3, &visible),
                (6, &prior_tiers),
                (7, &view),
                (8, &counters),
            ],
        );
        Self {
            cull,
            finalize,
            bindings,
            view,
            counters,
            prior_tiers,
            visible,
            draws: None,
        }
    }

    pub(super) fn arguments(&self) -> &wgpu::Buffer {
        &self.draws.as_ref().unwrap().arguments
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batch: VisibilityFrame<'_>,
        draws: &[Draw],
        aggregate: &wgpu::Buffer,
        capacity: usize,
    ) -> Result<BufferUpdate> {
        let levels = level_count(batch);
        queue.write_buffer(
            &self.view,
            0,
            bytemuck::bytes_of(&LodView::new(batch, levels)),
        );
        let mesh = batch.mesh().unwrap();
        let ranges = (0..draws.len().max(1)).flat_map(|draw| {
            let base = draws.get(draw).map_or_else(
                || 0..index_count(batch) as u32,
                |draw| draw.first_vertex..draw.first_vertex + draw.vertex_count,
            );
            (0..levels).map(move |tier| {
                let indices = mesh.lod_index_range(tier, draw, base.clone());
                [
                    indices.end - indices.start,
                    0,
                    indices.start,
                    0,
                    (tier * capacity) as u32,
                ]
            })
        });
        let count = draws.len().max(1) * levels;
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
            self.draws = Some(gpu_errors(device, "creating visibility LOD draws", || {
                let arguments = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Visibility LOD indirect draws"),
                    contents: bytemuck::cast_slice(&parameters),
                    usage: Usage::STORAGE | Usage::INDIRECT | Usage::COPY_DST,
                });
                let bindings = bind_cull_buffers(
                    device,
                    &self.finalize,
                    [
                        (4, aggregate),
                        (5, &arguments),
                        (7, &self.view),
                        (8, &self.counters),
                    ],
                );
                LodDraws {
                    arguments,
                    bindings,
                    parameters,
                }
            })?);
        }
        Ok(BufferUpdate::Upload)
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        candidates: usize,
        reset_tiers: bool,
        timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let draws = self.draws.as_ref().unwrap();
        encoder.clear_buffer(&self.counters, 0, None);
        if reset_tiers {
            encoder.clear_buffer(&self.prior_tiers, 0, None);
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Frustum visibility and LODs"),
            timestamp_writes,
        });
        if candidates > 0 {
            pass.set_pipeline(&self.cull);
            pass.set_bind_group(0, &self.bindings, &[]);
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

struct LodDraws {
    arguments: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    parameters: Vec<[u32; 5]>,
}

pub(super) fn bind_cull_buffers<const N: usize>(
    device: &wgpu::Device,
    pipeline: &wgpu::ComputePipeline,
    buffers: [(u32, &wgpu::Buffer); N],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Visibility compute bindings"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &buffers.map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        }),
    })
}
