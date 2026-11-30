use std::sync::Arc;

use anyhow::{Result, ensure};
use wgpu::BufferUsages;
use zeph_rhi::radiance_3d::{Buffer, CACHE_SHADER, Plan, RECONSTRUCT_SHADER, Stage};

use crate::gpu_errors;

const STAGE_COUNT: usize = Stage::ALL.len();
const BUFFER_COUNT: usize = Buffer::ALL.len();
const RESOLVE_LANES: u32 = 128;

/// Persistent resources for one 3D radiance workload on a wgpu device.
pub struct Compute {
    device: wgpu::Device,
    parallel_pack: bool,
    pipelines: [Pipeline; STAGE_COUNT],
    workload: Option<Workload>,
}

struct Pipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    entry: &'static str,
}

struct Workload {
    plan: Arc<Plan>,
    buffers: Buffers,
    dispatch: [u32; STAGE_COUNT],
    build: Build,
}

#[derive(Clone)]
struct Buffers {
    storage: [wgpu::Buffer; BUFFER_COUNT],
    groups: [wgpu::BindGroup; STAGE_COUNT],
}

#[derive(PartialEq, Eq)]
enum Build {
    Needed,
    Recorded,
    Submitted,
}

impl Compute {
    pub fn new(device: &wgpu::Device, parallel_pack: bool) -> Result<Self> {
        let limits = device.limits();
        ensure!(
            limits.max_bind_groups >= 1
                && limits.max_bindings_per_bind_group > 5
                && limits.max_storage_buffers_per_shader_stage >= 4
                && limits.max_compute_workgroup_size_x >= RESOLVE_LANES
                && limits.max_compute_workgroup_size_y >= 1
                && limits.max_compute_workgroup_size_z >= 1
                && limits.max_compute_invocations_per_workgroup >= RESOLVE_LANES,
            "3D radiance compute pipelines exceed wgpu device limits"
        );

        gpu_errors(device, "creating wgpu 3D radiance pipelines", || {
            let cache = shader(device, "3D radiance cache", CACHE_SHADER);
            let reconstruction = shader(device, "3D radiance reconstruction", RECONSTRUCT_SHADER);
            let pipelines = Stage::ALL.map(|stage| {
                let module = match stage {
                    Stage::Spatial | Stage::Resolve => &reconstruction,
                    _ => &cache,
                };
                Pipeline::new(device, module, stage, parallel_pack)
            });
            Self {
                device: device.clone(),
                parallel_pack,
                pipelines,
                workload: None,
            }
        })
    }

    /// Upload a changed plan using the queue belonging to this executor's device.
    /// Submit or discard encoders using the previous plan before preparing another plan.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plan: &Arc<Plan>,
    ) -> Result<bool> {
        ensure!(
            *device == self.device,
            "3D radiance executor belongs to a different wgpu device"
        );
        if self
            .workload
            .as_ref()
            .is_some_and(|workload| Arc::ptr_eq(&workload.plan, plan))
        {
            return Ok(false);
        }

        let limits = device.limits();
        let storage_limit = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let previous = self
            .workload
            .as_ref()
            .map(|current| current.buffers.storage.each_ref().map(wgpu::Buffer::size));
        let sizes = plan.buffer_capacities(previous, storage_limit);
        let dispatch = Stage::ALL.map(|stage| plan.groups(stage, self.parallel_pack));
        ensure!(
            sizes.iter().all(|size| (1..=storage_limit).contains(size))
                && dispatch.iter().all(
                    |groups| (1..=limits.max_compute_workgroups_per_dimension).contains(groups)
                ),
            "3D radiance workload exceeds wgpu device limits"
        );

        let buffers = self.prepare_buffers(device, sizes)?;
        if let Err(error) = gpu_errors(device, "uploading wgpu 3D radiance inputs", || {
            queue.write_buffer(
                &buffers.storage[Buffer::Scene as usize],
                0,
                bytemuck::cast_slice(plan.scene_words()),
            );
            for (offset, words) in plan.packet_uploads() {
                queue.write_buffer(
                    &buffers.storage[Buffer::Packet as usize],
                    offset,
                    bytemuck::cast_slice(words),
                );
            }
        }) {
            self.workload = None;
            return Err(error);
        }
        self.workload = Some(Workload {
            plan: Arc::clone(plan),
            buffers,
            dispatch,
            build: Build::Needed,
        });
        Ok(true)
    }

    /// Record the pending build before commands that read its output.
    pub fn record(&mut self, encoder: &mut wgpu::CommandEncoder) -> Result<bool> {
        let Some(workload) = &mut self.workload else {
            return Ok(false);
        };
        if workload.build == Build::Submitted {
            return Ok(false);
        }
        gpu_errors(&self.device, "recording wgpu 3D radiance compute", || {
            for ((pipeline, group), dispatch) in self
                .pipelines
                .iter()
                .zip(&workload.buffers.groups)
                .zip(workload.dispatch)
            {
                // The packet transitions from writable storage to read-only storage.
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some(pipeline.entry),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline.pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(dispatch, 1, 1);
            }
        })?;
        workload.build = Build::Recorded;
        Ok(true)
    }

    /// Acknowledge a recorded build after successfully submitting its encoder on the same queue.
    /// A discarded encoder leaves the build available to record again.
    pub fn mark_submitted(&mut self) {
        if let Some(workload) = &mut self.workload
            && workload.build == Build::Recorded
        {
            workload.build = Build::Submitted;
        }
    }

    /// Receiver lighting becomes available after the build in queue order.
    pub fn output(&self) -> Option<&wgpu::Buffer> {
        Some(&self.workload.as_ref()?.buffers.storage[Buffer::Lighting as usize])
    }

    fn prepare_buffers(
        &self,
        device: &wgpu::Device,
        sizes: [u64; BUFFER_COUNT],
    ) -> Result<Buffers> {
        let previous = self.workload.as_ref().map(|workload| &workload.buffers);
        if let Some(previous) = previous
            && previous.storage.each_ref().map(wgpu::Buffer::size) == sizes
        {
            return Ok(previous.clone());
        }

        gpu_errors(device, "allocating wgpu 3D radiance buffers", || {
            let storage = Buffer::ALL.map(|role| {
                let index = role as usize;
                let size = sizes[index];
                previous
                    .map(|buffers| &buffers.storage[index])
                    .filter(|buffer| buffer.size() == size)
                    .cloned()
                    .unwrap_or_else(|| create_buffer(device, role, size))
            });
            let groups = std::array::from_fn(|index| {
                let pipeline = &self.pipelines[index];
                let entries = Stage::ALL[index]
                    .bindings()
                    .iter()
                    .map(|&(binding, role)| wgpu::BindGroupEntry {
                        binding,
                        resource: storage[role as usize].as_entire_binding(),
                    })
                    .collect::<Vec<_>>();
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(pipeline.entry),
                    layout: &pipeline.layout,
                    entries: &entries,
                })
            });
            Buffers { storage, groups }
        })
    }
}

impl Pipeline {
    fn new(
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        stage: Stage,
        parallel_pack: bool,
    ) -> Self {
        let entry = stage.entry(parallel_pack);
        let entries = stage
            .bindings()
            .iter()
            .map(|&(binding, _)| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage {
                        read_only: binding == 0,
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect::<Vec<_>>();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(entry),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(entry),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&pipeline_layout),
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        Self {
            layout,
            pipeline,
            entry,
        }
    }
}

fn shader(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

fn create_buffer(device: &wgpu::Device, role: Buffer, size: u64) -> wgpu::Buffer {
    let (label, extra) = match role {
        Buffer::Scene => ("3D radiance scene", BufferUsages::COPY_DST),
        Buffer::Rays => ("3D radiance rays", BufferUsages::empty()),
        Buffer::Tallies => ("3D radiance tallies", BufferUsages::empty()),
        Buffer::Packet => ("3D radiance packet", BufferUsages::COPY_DST),
        Buffer::Spatial => ("3D radiance spatial scratch", BufferUsages::empty()),
        Buffer::Lighting => ("3D radiance receiver lighting", BufferUsages::COPY_SRC),
    };
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: BufferUsages::STORAGE | extra,
        mapped_at_creation: false,
    })
}
