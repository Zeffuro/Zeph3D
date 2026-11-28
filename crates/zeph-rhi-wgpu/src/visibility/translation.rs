use bytemuck::{Pod, Zeroable};
use wgpu::BufferUsages as Usage;
use zeph_rhi::{BufferUpdate, VisibilityTranslationSource};

use super::{bind, buffer, cull::WORKGROUP_SIZE};

#[derive(Pod, Zeroable, Clone, Copy)]
#[repr(C)]
struct Translation {
    displacement: [f32; 3],
    count: u32,
}

pub(super) struct TranslationFill {
    pipeline: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
    parameters: wgpu::Buffer,
    base: wgpu::Buffer,
    signs: wgpu::Buffer,
    source: Option<VisibilityTranslationSource>,
}

impl TranslationFill {
    pub(super) fn new(device: &wgpu::Device, candidates: &wgpu::Buffer, capacity: usize) -> Self {
        let parameters = buffer(
            device,
            "Indexed visibility translation",
            size_of::<Translation>() as u64,
            Usage::UNIFORM | Usage::COPY_DST,
        );
        let base = buffer(
            device,
            "Indexed visibility translation base",
            candidates.size(),
            Usage::STORAGE | Usage::COPY_DST,
        );
        let signs = buffer(
            device,
            "Indexed visibility translation signs",
            (capacity.div_ceil(32) * size_of::<u32>()) as u64,
            Usage::STORAGE | Usage::COPY_DST,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Indexed visibility translation shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../shaders/visibility/translation.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Translate indexed visibility candidates"),
            layout: None,
            module: &shader,
            entry_point: Some("translate_candidates"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bindings = bind(
            device,
            &pipeline.get_bind_group_layout(0),
            [&base, &signs, &parameters, candidates],
        );
        Self {
            pipeline,
            bindings,
            parameters,
            base,
            signs,
            source: None,
        }
    }

    pub(super) fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        source: &VisibilityTranslationSource,
        displacement: [f32; 3],
    ) -> BufferUpdate {
        queue.write_buffer(
            &self.parameters,
            0,
            bytemuck::bytes_of(&Translation {
                displacement,
                count: source.base().len() as u32,
            }),
        );
        if self
            .source
            .as_ref()
            .is_some_and(|old| old.same_allocation(source))
        {
            return BufferUpdate::Resident;
        }
        queue.write_buffer(
            &self.base,
            0,
            bytemuck::cast_slice(source.base().as_slice()),
        );
        queue.write_buffer(
            &self.signs,
            0,
            bytemuck::cast_slice(source.negative_words()),
        );
        self.source = Some(source.clone());
        BufferUpdate::Upload
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        count: usize,
        timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Translate indexed visibility candidates"),
            timestamp_writes,
        });
        self.dispatch(&mut pass, count);
    }

    pub(super) fn inputs(&self) -> [&wgpu::Buffer; 3] {
        [&self.parameters, &self.base, &self.signs]
    }

    pub(super) fn dispatch(&self, pass: &mut wgpu::ComputePass<'_>, count: usize) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.dispatch_workgroups((count as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
    }
}
