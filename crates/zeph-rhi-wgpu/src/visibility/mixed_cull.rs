use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{BufferUpdate, Draw, MAX_VISIBILITY_MESH_GROUPS, VisibilityFrame};

use super::{buffer, cull::WORKGROUP_SIZE, lod_cull::bind_cull_buffers};
use crate::gpu_errors;

pub(super) fn supported(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE)
        && device.limits().max_bindings_per_bind_group > 7
        && device.limits().max_uniform_buffer_binding_size >= size_of::<MeshGroups>() as u64
}

#[derive(Pod, Zeroable, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
struct MeshGroups {
    counts: [u32; 4],
    ranges: [[u32; 4]; MAX_VISIBILITY_MESH_GROUPS],
}

impl MeshGroups {
    fn new(batch: VisibilityFrame<'_>) -> Self {
        let draw_ends = batch.mesh().unwrap().draw_group_ends();
        let slot_ends = batch.resident_instances().unwrap().group_ends();
        let mut groups = Self {
            counts: [batch.instance_count() as u32, draw_ends.len() as u32, 0, 0],
            ranges: [[0; 4]; MAX_VISIBILITY_MESH_GROUPS],
        };
        let mut start = 0;
        for ((range, &end), &draw_end) in groups.ranges.iter_mut().zip(slot_ends).zip(draw_ends) {
            *range = [start, end, draw_end, 0];
            start = end;
        }
        groups
    }
}

pub(super) struct MixedCull {
    cull: wgpu::ComputePipeline,
    finalize: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
    groups: wgpu::Buffer,
    counters: wgpu::Buffer,
    layout: Option<MeshGroups>,
    draws: Option<GroupDraws>,
}

struct GroupDraws {
    arguments: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    parameters: Vec<[u32; 5]>,
}

impl MixedCull {
    pub(super) fn new(
        device: &wgpu::Device,
        camera: &wgpu::Buffer,
        instances: &wgpu::Buffer,
        visible: &wgpu::Buffer,
    ) -> Self {
        let groups = buffer(
            device,
            "Visibility mesh groups",
            size_of::<MeshGroups>() as u64,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let counters = buffer(
            device,
            "Visibility mesh group counters",
            (MAX_VISIBILITY_MESH_GROUPS * size_of::<u32>()) as u64,
            Usage::STORAGE | Usage::COPY_DST,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Visibility mixed mesh shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../../shaders/visibility/cull.wgsl"),
                    include_str!("../../shaders/visibility/mixed_cull.wgsl"),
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
        let cull = pipeline("cull_mesh_groups");
        let finalize = pipeline("finalize_group_draws");
        let bindings = bind_cull_buffers(
            device,
            &cull,
            [
                (0, camera),
                (2, instances),
                (3, visible),
                (6, &groups),
                (7, &counters),
            ],
        );
        Self {
            cull,
            finalize,
            bindings,
            groups,
            counters,
            layout: None,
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
    ) -> Result<BufferUpdate> {
        let layout = MeshGroups::new(batch);
        let layout_changed = self.layout != Some(layout);
        if layout_changed {
            queue.write_buffer(&self.groups, 0, bytemuck::bytes_of(&layout));
            self.layout = Some(layout);
        }
        let mesh = batch.mesh().unwrap();
        let parameters = draws.iter().enumerate().map(|(index, draw)| {
            [
                draw.vertex_count,
                0,
                draw.first_vertex,
                0,
                layout.ranges[mesh.draw_group(index)][0],
            ]
        });
        if let Some(draws) = &mut self.draws
            && draws.parameters.len() == parameters.len()
        {
            if draws.parameters.iter().copied().eq(parameters.clone()) {
                return Ok(if layout_changed {
                    BufferUpdate::Upload
                } else {
                    BufferUpdate::Resident
                });
            }
            draws
                .parameters
                .iter_mut()
                .zip(parameters)
                .for_each(|(slot, args)| *slot = args);
            queue.write_buffer(&draws.arguments, 0, bytemuck::cast_slice(&draws.parameters));
        } else {
            let parameters = parameters.collect::<Vec<_>>();
            self.draws = Some(gpu_errors(
                device,
                "creating visibility group draws",
                || {
                    let arguments = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Visibility mesh group indirect draws"),
                        contents: bytemuck::cast_slice(&parameters),
                        usage: Usage::STORAGE | Usage::INDIRECT | Usage::COPY_DST,
                    });
                    let bindings = bind_cull_buffers(
                        device,
                        &self.finalize,
                        [
                            (4, aggregate),
                            (5, &arguments),
                            (6, &self.groups),
                            (7, &self.counters),
                        ],
                    );
                    GroupDraws {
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
        timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let draws = self.draws.as_ref().unwrap();
        encoder.clear_buffer(&self.counters, 0, None);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Frustum visibility by mesh"),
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
