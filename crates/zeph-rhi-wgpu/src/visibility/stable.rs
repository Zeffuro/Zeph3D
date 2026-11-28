use wgpu::BufferUsages as Usage;

use super::{buffer, cull::WORKGROUP_SIZE};

pub(super) fn supported(device: &wgpu::Device) -> bool {
    let limits = device.limits();
    limits.max_bindings_per_bind_group > 6
        && limits.max_compute_workgroup_storage_size >= 2 * size_of::<u32>() as u32
}

pub(super) struct StableCull {
    mark: Stage,
    scan: Stage,
    scatter: Stage,
}

impl StableCull {
    pub fn new(
        device: &wgpu::Device,
        capacity: usize,
        view: &wgpu::Buffer,
        counts: &wgpu::Buffer,
        instances: &wgpu::Buffer,
        visible: &wgpu::Buffer,
        indirect: &wgpu::Buffer,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Stable frustum visibility shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../shaders/visibility/cull.wgsl").into(),
            ),
        });
        // Two 32-bit visibility masks and one exclusive offset per 64 input slots.
        let blocks = buffer(
            device,
            "Visibility source-order blocks",
            capacity.div_ceil(WORKGROUP_SIZE as usize) as u64 * 3 * size_of::<u32>() as u64,
            Usage::STORAGE,
        );
        Self {
            mark: Stage::new(
                device,
                &shader,
                "mark_visible",
                [(0, view), (1, counts), (2, instances), (6, &blocks)],
            ),
            scan: Stage::new(
                device,
                &shader,
                "scan_blocks",
                [(1, counts), (4, indirect), (6, &blocks)],
            ),
            scatter: Stage::new(
                device,
                &shader,
                "scatter_visible",
                [(1, counts), (3, visible), (6, &blocks)],
            ),
        }
    }

    pub fn encode(&self, pass: &mut wgpu::ComputePass<'_>, blocks: u32) {
        self.mark.dispatch(pass, blocks);
        self.scan.dispatch(pass, 1);
        self.scatter.dispatch(pass, blocks);
    }
}

struct Stage {
    pipeline: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
}

impl Stage {
    fn new<const N: usize>(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        entry: &str,
        buffers: [(u32, &wgpu::Buffer); N],
    ) -> Self {
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: None,
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        let entries = buffers.map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(entry),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Self { pipeline, bindings }
    }

    fn dispatch(&self, pass: &mut wgpu::ComputePass<'_>, count: u32) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.dispatch_workgroups(count, 1, 1);
    }
}
