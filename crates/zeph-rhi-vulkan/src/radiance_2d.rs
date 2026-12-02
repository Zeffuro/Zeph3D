use std::rc::Rc;

use anyhow::{Result, ensure};
use ash::vk;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Draw, DrawTexture, Extent,
    radiance_2d::{Block, ComputeUniforms, Lighting, MAX_BLOCKS, Plan, SpriteUniforms},
};

use crate::{
    buffer::{BufferMemory, HostBuffer, MappedHostBuffer},
    context::Gpu,
    pipeline::{Blend, Graphics, Pipeline, mesh_attributes, mesh_bindings},
    target::DrawTarget,
};

const COMPUTE_PASSES: usize = 5;
const UNIFORM: vk::DescriptorType = vk::DescriptorType::UNIFORM_BUFFER;
const STORAGE: vk::DescriptorType = vk::DescriptorType::STORAGE_BUFFER;

pub(crate) struct Radiance2d {
    fields: Option<Fields>,
    raster: Option<(vk::Format, AntiAliasing, Pipeline)>,
    compute: [Pipeline; 2],
    layouts: [DescriptorLayout; 2],
}

impl Radiance2d {
    pub fn new(gpu: &Rc<Gpu>) -> Result<Self> {
        ensure!(
            gpu.has_compute_queue(),
            "Vulkan 2D radiance cascades require a graphics queue with compute support"
        );
        let compute_layout = DescriptorLayout::new(
            gpu,
            vk::ShaderStageFlags::COMPUTE,
            [UNIFORM, STORAGE, STORAGE, STORAGE],
        )?;
        let sprite_layout =
            DescriptorLayout::new(gpu, vk::ShaderStageFlags::FRAGMENT, [UNIFORM, STORAGE])?;
        let shader = include_bytes!(concat!(env!("OUT_DIR"), "/radiance_cascades_2d.spv"));
        Ok(Self {
            fields: None,
            raster: None,
            compute: [
                Pipeline::compute(gpu.clone(), compute_layout.handle, shader, c"cascade")?,
                Pipeline::compute(gpu.clone(), compute_layout.handle, shader, c"resolve")?,
            ],
            layouts: [compute_layout, sprite_layout],
        })
    }

    pub fn prepare(
        &mut self,
        gpu: &Rc<Gpu>,
        target: DrawTarget<'_>,
        texture_layout: vk::DescriptorSetLayout,
        lighting: Lighting<'_>,
    ) -> Result<[u32; COMPUTE_PASSES]> {
        let plan = Plan::new(
            lighting,
            Extent {
                width: target.extent.width,
                height: target.extent.height,
            },
        )?;
        let format = target.format.format;
        let aa = target.pipelines.anti_aliasing();
        if self
            .raster
            .as_ref()
            .is_none_or(|(color, samples, _)| *color != format || *samples != aa)
        {
            let bindings = mesh_bindings();
            let attributes = mesh_attributes();
            let input = vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings[..1])
                .vertex_attribute_descriptions(&attributes[..5]);
            let pipeline = Pipeline::new(
                gpu.clone(),
                &[texture_layout, self.layouts[1].handle],
                Graphics {
                    shader: include_bytes!(concat!(env!("OUT_DIR"), "/radiance_sprite_2d.spv")),
                    vertex: c"vs_main",
                    fragment: Some(c"fs_radiance_2d"),
                    input,
                    colors: &[format],
                    depth: true,
                    blend: Blend::Replace,
                    anti_aliasing: aa,
                },
            )?;
            self.raster = Some((format, aa, pipeline));
        }
        let groups = plan.passes.map(|pass| pass.workgroups);
        let handles = self.layouts.each_ref().map(|layout| layout.handle);
        let indices = plan.passes.map(|pass| [pass.parent, pass.destination]);
        let sizes = [
            plan.scratch_bytes[0],
            plan.scratch_bytes[1],
            plan.output_bytes,
        ];
        if self.fields.as_ref().is_none_or(|fields| {
            fields.indices != indices
                || fields.storage.each_ref().map(|buffer| buffer.size as u64) != sizes
        }) {
            let limits = gpu.physical_limits();
            ensure!(
                sizes
                    .iter()
                    .all(|&size| size <= u64::from(limits.max_storage_buffer_range))
                    && groups
                        .iter()
                        .all(|&count| count <= limits.max_compute_work_group_count[0]),
                "Vulkan 2D radiance cascade dimensions exceed device limits"
            );
            self.fields = Some(Fields::new(
                gpu,
                sizes,
                indices,
                handles,
                limits.min_uniform_buffer_offset_alignment as usize,
            )?);
        }
        self.fields
            .as_mut()
            .expect("prepared radiance fields")
            .write(&plan)?;
        Ok(groups)
    }

    pub fn record(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        groups: [u32; COMPUTE_PASSES],
    ) {
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};

        let fields = self.fields.as_ref().expect("prepared radiance fields");
        for (index, (set, count)) in fields.compute_sets.into_iter().zip(groups).enumerate() {
            let resolve = index + 1 == COMPUTE_PASSES;
            let pipeline = &self.compute[usize::from(resolve)];
            let barrier = vk::MemoryBarrier2::default()
                .src_stage_mask(Stage::COMPUTE_SHADER)
                .src_access_mask(Access::SHADER_STORAGE_WRITE)
                .dst_stage_mask(if resolve {
                    Stage::FRAGMENT_SHADER
                } else {
                    Stage::COMPUTE_SHADER
                })
                .dst_access_mask(if resolve {
                    Access::SHADER_STORAGE_READ
                } else {
                    Access::SHADER_STORAGE_READ | Access::SHADER_STORAGE_WRITE
                });
            unsafe {
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline.handle);
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    pipeline.layout,
                    0,
                    &[set],
                    &[],
                );
                device.cmd_dispatch(cmd, count, 1, 1);
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().memory_barriers(&[barrier]),
                );
            }
        }
    }

    pub fn sprite(&self) -> (&Pipeline, vk::DescriptorSet) {
        (
            &self
                .raster
                .as_ref()
                .expect("prepared radiance sprite pipeline")
                .2,
            self.fields
                .as_ref()
                .expect("prepared radiance fields")
                .raster_set,
        )
    }
}

pub(crate) fn receives_lighting(draw: Draw) -> bool {
    matches!(draw.texture, Some(DrawTexture::Sprite(_))) && draw.alpha == AlphaMode::Opaque
}

struct DescriptorLayout {
    handle: vk::DescriptorSetLayout,
    gpu: Rc<Gpu>,
}

impl DescriptorLayout {
    fn new<const N: usize>(
        gpu: &Rc<Gpu>,
        stage: vk::ShaderStageFlags,
        types: [vk::DescriptorType; N],
    ) -> Result<Self> {
        let entries: [_; N] = std::array::from_fn(|index| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(index as u32)
                .descriptor_type(types[index])
                .descriptor_count(1)
                .stage_flags(stage)
        });
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&entries);
        let handle = unsafe { gpu.device.create_descriptor_set_layout(&info, None) }?;
        Ok(Self {
            handle,
            gpu: gpu.clone(),
        })
    }
}

impl Drop for DescriptorLayout {
    fn drop(&mut self) {
        unsafe {
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.handle, None)
        };
    }
}

struct Fields {
    pool: vk::DescriptorPool,
    compute_sets: [vk::DescriptorSet; COMPUTE_PASSES],
    raster_set: vk::DescriptorSet,
    uniforms: MappedHostBuffer,
    uniform_stride: usize,
    uniform_upload: Vec<u8>,
    blocks: MappedHostBuffer,
    storage: [BufferMemory; 3],
    indices: [[usize; 2]; COMPUTE_PASSES],
    gpu: Rc<Gpu>,
}

impl Fields {
    fn new(
        gpu: &Rc<Gpu>,
        sizes: [u64; 3],
        indices: [[usize; 2]; COMPUTE_PASSES],
        layouts: [vk::DescriptorSetLayout; 2],
        uniform_alignment: usize,
    ) -> Result<Self> {
        let uniform_stride = size_of::<ComputeUniforms>()
            .max(size_of::<SpriteUniforms>())
            .next_multiple_of(uniform_alignment);
        let uniform_bytes = uniform_stride * (COMPUTE_PASSES + 1);
        let mapped = |size, usage| {
            MappedHostBuffer::new(HostBuffer::new(
                gpu.clone(),
                size,
                usage,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?)
        };
        let storage = |size| {
            BufferMemory::new(
                gpu.clone(),
                size,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                vk::MemoryPropertyFlags::empty(),
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
        };
        let mut fields = Self {
            pool: vk::DescriptorPool::null(),
            compute_sets: [vk::DescriptorSet::null(); COMPUTE_PASSES],
            raster_set: vk::DescriptorSet::null(),
            uniforms: mapped(uniform_bytes, vk::BufferUsageFlags::UNIFORM_BUFFER)?,
            uniform_stride,
            uniform_upload: vec![0; uniform_bytes],
            blocks: mapped(
                MAX_BLOCKS * size_of::<Block>(),
                vk::BufferUsageFlags::STORAGE_BUFFER,
            )?,
            storage: [
                storage(sizes[0] as usize)?,
                storage(sizes[1] as usize)?,
                storage(sizes[2] as usize)?,
            ],
            indices,
            gpu: gpu.clone(),
        };
        let count = COMPUTE_PASSES as u32;
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(UNIFORM)
                .descriptor_count(count + 1),
            vk::DescriptorPoolSize::default()
                .ty(STORAGE)
                .descriptor_count(count * 3 + 1),
        ];
        let pool = vk::DescriptorPoolCreateInfo::default()
            .max_sets(count + 1)
            .pool_sizes(&sizes);
        fields.pool = unsafe { gpu.device.create_descriptor_pool(&pool, None) }?;
        let mut set_layouts = [layouts[0]; COMPUTE_PASSES + 1];
        set_layouts[COMPUTE_PASSES] = layouts[1];
        let allocate = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(fields.pool)
            .set_layouts(&set_layouts);
        let sets = unsafe { gpu.device.allocate_descriptor_sets(&allocate) }?;
        fields.compute_sets.copy_from_slice(&sets[..COMPUTE_PASSES]);
        fields.raster_set = sets[COMPUTE_PASSES];
        fields.bind();
        Ok(fields)
    }

    fn bind(&self) {
        let storage = self.storage.each_ref().map(|buffer| {
            vk::DescriptorBufferInfo::default()
                .buffer(buffer.handle)
                .range(buffer.size as u64)
        });
        let blocks = vk::DescriptorBufferInfo::default()
            .buffer(self.blocks.handle())
            .range(vk::WHOLE_SIZE);
        let uniform = |index: usize, size: usize| {
            vk::DescriptorBufferInfo::default()
                .buffer(self.uniforms.handle())
                .offset((index * self.uniform_stride) as u64)
                .range(size as u64)
        };
        for (index, (set, [parent, destination])) in
            self.compute_sets.into_iter().zip(self.indices).enumerate()
        {
            self.bind_set(
                set,
                [
                    uniform(index, size_of::<ComputeUniforms>()),
                    blocks,
                    storage[parent],
                    storage[destination],
                ],
            );
        }
        self.bind_set(
            self.raster_set,
            [
                uniform(COMPUTE_PASSES, size_of::<SpriteUniforms>()),
                storage[2],
            ],
        );
    }

    fn bind_set<const N: usize>(
        &self,
        set: vk::DescriptorSet,
        infos: [vk::DescriptorBufferInfo; N],
    ) {
        let writes: [_; N] = std::array::from_fn(|index| {
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(index as u32)
                .descriptor_type(if index == 0 { UNIFORM } else { STORAGE })
                .buffer_info(std::slice::from_ref(&infos[index]))
        });
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
    }

    fn write(&mut self, plan: &Plan) -> Result<()> {
        for (index, pass) in plan.passes.iter().enumerate() {
            let offset = self.uniform_stride * index;
            let bytes = bytemuck::bytes_of(&pass.parameters);
            self.uniform_upload[offset..offset + bytes.len()].copy_from_slice(bytes);
        }
        let offset = self.uniform_stride * COMPUTE_PASSES;
        let bytes = bytemuck::bytes_of(&plan.sprite);
        self.uniform_upload[offset..offset + bytes.len()].copy_from_slice(bytes);
        self.uniforms.write(&self.uniform_upload)?;
        self.blocks.write(bytemuck::cast_slice(&plan.blocks))
    }
}

impl Drop for Fields {
    fn drop(&mut self) {
        unsafe { self.gpu.device.destroy_descriptor_pool(self.pool, None) };
    }
}
