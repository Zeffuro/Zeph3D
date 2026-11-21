use anyhow::{Result, ensure};
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{VISIBILITY_INDICES, VISIBILITY_VERTICES, VisibilityFrame, VisibilityInstance};

use crate::{attachments::DEPTH_FORMAT, timing::Timing};

const WORKGROUP_SIZE: u32 = 64;
pub(super) const DRAW_BYTES: u64 = size_of::<[u32; 5]>() as u64;
pub(super) const MAX_PROBE_INSTANCES: usize = 1_000_000;

pub(super) fn supported(adapter: &wgpu::Adapter, device: &wgpu::Device) -> bool {
    use wgpu::DownlevelFlags as Flags;

    let flags = Flags::COMPUTE_SHADERS | Flags::VERTEX_STORAGE | Flags::INDIRECT_EXECUTION;
    adapter.get_downlevel_capabilities().flags.contains(flags)
        && device.limits().max_storage_buffers_per_shader_stage >= 3
        && device.limits().max_compute_workgroup_size_x >= WORKGROUP_SIZE
        && device.limits().max_compute_invocations_per_workgroup >= WORKGROUP_SIZE
}

pub(super) struct Culler {
    pipeline: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
    view: wgpu::Buffer,
    counts: wgpu::Buffer,
    instances: wgpu::Buffer,
    pub(super) visible: wgpu::Buffer,
    pub(super) indirect: wgpu::Buffer,
    capacity: usize,
}

impl Culler {
    pub(super) fn new(device: &wgpu::Device, capacity: usize) -> Result<Self> {
        ensure!(
            capacity > 0 && capacity <= MAX_PROBE_INSTANCES,
            "invalid GPU visibility capacity"
        );
        let limits = device.limits();
        let instance_bytes = (capacity * size_of::<VisibilityInstance>()) as u64;
        ensure!(
            instance_bytes <= limits.max_storage_buffer_binding_size
                && instance_bytes <= limits.max_buffer_size
                && (capacity as u32).div_ceil(WORKGROUP_SIZE)
                    <= limits.max_compute_workgroups_per_dimension,
            "visibility capacity exceeds wgpu buffer or dispatch limits"
        );
        let view = buffer(
            device,
            "Visibility camera",
            size_of::<zeph_rhi::VisibilityView>() as u64,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let counts = buffer(
            device,
            "Visibility instance count",
            16,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let instances = buffer(
            device,
            "Visibility instances",
            instance_bytes,
            Usage::STORAGE | Usage::COPY_DST,
        );
        let visible = buffer(
            device,
            "Visible instance IDs",
            (capacity * size_of::<u32>()) as u64,
            Usage::STORAGE | Usage::COPY_SRC,
        );
        let indirect = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Visibility indirect draw"),
            contents: bytemuck::cast_slice(&[VISIBILITY_INDICES.len() as u32, 0, 0, 0, 0]),
            usage: Usage::STORAGE | Usage::INDIRECT | Usage::COPY_SRC | Usage::COPY_DST,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Frustum visibility shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("visibility_cull.wgsl").into()),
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
            view,
            counts,
            instances,
            visible,
            indirect,
            capacity,
        })
    }

    pub(super) fn capacity(&self) -> usize {
        self.capacity
    }

    pub(super) fn write(&self, queue: &wgpu::Queue, batch: VisibilityFrame<'_>) {
        assert!(batch.instances.len() <= self.capacity);
        queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&batch.view));
        queue.write_buffer(
            &self.counts,
            0,
            bytemuck::cast_slice(&[batch.instances.len() as u32, 0, 0, 0]),
        );
        if !batch.instances.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(batch.instances));
        }
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        count: usize,
        timing: Option<&Timing>,
    ) {
        // index_count and offsets stay fixed; the compute pass owns instance_count.
        encoder.clear_buffer(&self.indirect, 4, Some(4));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Frustum visibility"),
            timestamp_writes: timing.map(|timing| timing.compute_writes(0)),
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        if count > 0 {
            pass.dispatch_workgroups((count as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
        }
    }
}

pub(super) struct Visibility {
    pub(super) culler: Culler,
    pipeline: wgpu::RenderPipeline,
    bindings: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
}

impl Visibility {
    pub(super) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        capacity: usize,
        samples: u32,
    ) -> Result<Self> {
        let culler = Culler::new(device, capacity)?;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Visibility draw shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("visibility_draw.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Visibility draw pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: size_of::<[f32; 4]>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4],
                }],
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
        let bindings = bind(
            device,
            &pipeline.get_bind_group_layout(0),
            [&culler.view, &culler.instances, &culler.visible],
        );
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Indexed unit cube vertices"),
            contents: bytemuck::cast_slice(&VISIBILITY_VERTICES),
            usage: Usage::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Unit cube indices"),
            contents: bytemuck::cast_slice(&VISIBILITY_INDICES),
            usage: Usage::INDEX,
        });
        Ok(Self {
            culler,
            pipeline,
            bindings,
            vertices,
            indices,
        })
    }

    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed_indirect(&self.culler.indirect, 0);
    }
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
