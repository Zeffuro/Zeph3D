use anyhow::{Result, ensure};
use wgpu::{BufferBindingType, BufferUsages as Usage, ShaderStages};
use zeph_rhi::{
    Extent,
    radiance_2d::{
        Block, COMPUTE_SHADER, ComputeUniforms, Lighting, Plan, SPRITE_SHADER, SpriteUniforms,
    },
};

use crate::{gpu_errors, timing::Timing};

use super::{
    RenderDevice, VERTEX_ATTRIBUTES,
    pipelines::{create_pipeline, vertex_layout},
};

const PASS_COUNT: usize = 5;
const WORKGROUP_SIZE: u32 = 64;

pub(super) struct Radiance2d {
    cascade: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    pub(super) sprite: wgpu::RenderPipeline,
    compute_layout: wgpu::BindGroupLayout,
    sprite_layout: wgpu::BindGroupLayout,
    uniforms: wgpu::Buffer,
    uniform_upload: Vec<u8>,
    uniform_stride: u32,
    buffers: Option<Buffers>,
    workgroups: [u32; PASS_COUNT],
}

struct Buffers {
    fields: [wgpu::Buffer; 3],
    blocks: wgpu::Buffer,
    routes: [[usize; 2]; PASS_COUNT],
    compute_groups: [wgpu::BindGroup; PASS_COUNT],
    sprite_group: wgpu::BindGroup,
}

impl RenderDevice {
    pub(super) fn prepare_radiance_2d(
        &mut self,
        extent: Extent,
        lighting: Lighting<'_>,
        samples: u32,
    ) -> Result<()> {
        let plan = Plan::new(lighting, extent)?;
        if self.radiance_2d.is_none() {
            use wgpu::DownlevelFlags as Flags;
            ensure!(
                self.adapter
                    .get_downlevel_capabilities()
                    .flags
                    .contains(Flags::COMPUTE_SHADERS | Flags::FRAGMENT_STORAGE),
                "2D Radiance Cascades requires compute shaders and fragment storage buffers"
            );
            self.radiance_2d = Some(gpu_errors(
                &self.device,
                "creating wgpu 2D Radiance Cascades pipelines",
                || {
                    Radiance2d::new(
                        &self.device,
                        self.color_format,
                        self.textures.layout(),
                        samples,
                    )
                },
            )?);
        }
        self.radiance_2d
            .as_mut()
            .unwrap()
            .prepare(&self.device, &self.queue, plan)
    }

    pub(super) fn encode_radiance_2d(&self, encoder: &mut wgpu::CommandEncoder) {
        self.radiance_2d
            .as_ref()
            .expect("prepared wgpu 2D Radiance Cascades")
            .encode(encoder, self.timing.as_ref());
    }
}

impl Radiance2d {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        textures: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        use BufferBindingType::{Storage, Uniform};
        let compute = ShaderStages::COMPUTE;
        let fragment = ShaderStages::FRAGMENT;
        let read = Storage { read_only: true };
        let compute_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("2D radiance cascade bindings"),
            entries: &[
                layout_entry(0, compute, Uniform, Some(size_of::<ComputeUniforms>())),
                layout_entry(1, compute, read, None),
                layout_entry(2, compute, read, None),
                layout_entry(3, compute, Storage { read_only: false }, None),
            ],
        });
        let sprite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("2D radiance sprite bindings"),
            entries: &[
                layout_entry(0, fragment, Uniform, Some(size_of::<SpriteUniforms>())),
                layout_entry(1, fragment, read, None),
            ],
        });
        let compute_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("2D radiance cascade pipeline layout"),
                bind_group_layouts: &[Some(&compute_layout)],
                immediate_size: 0,
            });
        let sprite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("2D radiance sprite pipeline layout"),
                bind_group_layouts: &[Some(textures), Some(&sprite_layout)],
                immediate_size: 0,
            });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("2D radiance cascade shader"),
            source: wgpu::ShaderSource::Wgsl(COMPUTE_SHADER.into()),
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&compute_pipeline_layout),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let alignment = device.limits().min_uniform_buffer_offset_alignment;
        let uniform_size = size_of::<ComputeUniforms>().max(size_of::<SpriteUniforms>()) as u32;
        let uniform_stride = uniform_size.div_ceil(alignment) * alignment;
        let upload_size = uniform_stride as usize * PASS_COUNT + size_of::<SpriteUniforms>();
        Self {
            cascade: pipeline("cascade"),
            resolve: pipeline("resolve"),
            sprite: create_pipeline(
                device,
                format,
                SPRITE_SHADER,
                ("vs_main", "fs_radiance_2d"),
                Some(&sprite_pipeline_layout),
                &[vertex_layout(&VERTEX_ATTRIBUTES[..3])],
                (Some(samples), false, None),
            ),
            compute_layout,
            sprite_layout,
            uniforms: buffer(
                device,
                "2D radiance parameters",
                upload_size as u64,
                Usage::UNIFORM | Usage::COPY_DST,
            ),
            uniform_upload: vec![0; upload_size],
            uniform_stride,
            buffers: None,
            workgroups: [0; PASS_COUNT],
        }
    }

    fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, plan: Plan) -> Result<()> {
        let [scratch_a, scratch_b] = plan.scratch_bytes;
        let sizes = [scratch_a, scratch_b, plan.output_bytes];
        let blocks = bytemuck::cast_slice(&plan.blocks);
        let blocks_size = blocks.len().max(size_of::<Block>()) as u64;
        let routes = plan
            .passes
            .each_ref()
            .map(|pass| [pass.parent, pass.destination]);
        let limits = device.limits();
        let max_storage = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        ensure!(
            limits.max_storage_buffers_per_shader_stage >= 3
                && limits.max_compute_workgroup_size_x >= WORKGROUP_SIZE
                && limits.max_compute_invocations_per_workgroup >= WORKGROUP_SIZE
                && sizes.iter().all(|&size| size <= max_storage)
                && blocks_size <= max_storage
                && plan
                    .passes
                    .iter()
                    .all(|pass| pass.workgroups <= limits.max_compute_workgroups_per_dimension),
            "2D Radiance Cascades exceeds wgpu device limits"
        );
        if self.buffers.as_ref().is_none_or(|buffers| {
            buffers.fields.each_ref().map(wgpu::Buffer::size) != sizes
                || buffers.blocks.size() < blocks_size
                || buffers.routes != routes
        }) {
            self.buffers = Some(gpu_errors(
                device,
                "allocating wgpu 2D radiance fields",
                || self.create_buffers(device, sizes, blocks_size, routes),
            )?);
        }
        let buffers = self.buffers.as_ref().unwrap();
        if !blocks.is_empty() {
            queue.write_buffer(&buffers.blocks, 0, blocks);
        }
        let stride = self.uniform_stride as usize;
        for (index, pass) in plan.passes.iter().enumerate() {
            let bytes = bytemuck::bytes_of(&pass.parameters);
            let start = index * stride;
            self.uniform_upload[start..start + bytes.len()].copy_from_slice(bytes);
            self.workgroups[index] = pass.workgroups;
        }
        self.uniform_upload[PASS_COUNT * stride..]
            .copy_from_slice(bytemuck::bytes_of(&plan.sprite));
        queue.write_buffer(&self.uniforms, 0, &self.uniform_upload);
        Ok(())
    }

    fn create_buffers(
        &self,
        device: &wgpu::Device,
        sizes: [u64; 3],
        blocks_size: u64,
        routes: [[usize; 2]; PASS_COUNT],
    ) -> Buffers {
        let previous = self.buffers.as_ref();
        let fields = std::array::from_fn(|index| {
            previous
                .map(|buffers| &buffers.fields[index])
                .filter(|field| field.size() == sizes[index])
                .cloned()
                .unwrap_or_else(|| {
                    buffer(device, "2D radiance field", sizes[index], Usage::STORAGE)
                })
        });
        let blocks = previous
            .map(|buffers| &buffers.blocks)
            .filter(|blocks| blocks.size() >= blocks_size)
            .cloned()
            .unwrap_or_else(|| {
                buffer(
                    device,
                    "2D radiance scene blocks",
                    blocks_size,
                    Usage::STORAGE | Usage::COPY_DST,
                )
            });
        let compute_groups = std::array::from_fn(|index| {
            let [parent, destination] = routes[index];
            bind_group(
                device,
                &self.compute_layout,
                [
                    self.uniform_binding::<ComputeUniforms>(index),
                    blocks.as_entire_binding(),
                    fields[parent].as_entire_binding(),
                    fields[destination].as_entire_binding(),
                ],
            )
        });
        let sprite_group = bind_group(
            device,
            &self.sprite_layout,
            [
                self.uniform_binding::<SpriteUniforms>(PASS_COUNT),
                fields[2].as_entire_binding(),
            ],
        );
        Buffers {
            fields,
            blocks,
            routes,
            compute_groups,
            sprite_group,
        }
    }

    fn uniform_binding<T>(&self, index: usize) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.uniforms,
            offset: index as u64 * u64::from(self.uniform_stride),
            size: wgpu::BufferSize::new(size_of::<T>() as u64),
        })
    }

    fn encode(&self, encoder: &mut wgpu::CommandEncoder, timing: Option<&Timing>) {
        let buffers = self.buffers.as_ref().unwrap();
        for (index, &workgroups) in self.workgroups.iter().enumerate() {
            let first = index == 0;
            let resolve = index == PASS_COUNT - 1;
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(if resolve {
                    "2D radiance resolve"
                } else {
                    "2D radiance cascade"
                }),
                timestamp_writes: timing
                    .filter(|_| first)
                    .map(|timing| timing.compute_start(0)),
            });
            pass.set_pipeline(if resolve {
                &self.resolve
            } else {
                &self.cascade
            });
            pass.set_bind_group(0, &buffers.compute_groups[index], &[]);
            pass.dispatch_workgroups(workgroups, 1, 1);
        }
    }

    pub(super) fn sprite_group(&self) -> &wgpu::BindGroup {
        &self.buffers.as_ref().unwrap().sprite_group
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

fn layout_entry(
    binding: u32,
    visibility: ShaderStages,
    ty: BufferBindingType,
    min_size: Option<usize>,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: min_size.and_then(|size| wgpu::BufferSize::new(size as u64)),
        },
        count: None,
    }
}

fn bind_group<const N: usize>(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resources: [wgpu::BindingResource<'_>; N],
) -> wgpu::BindGroup {
    let mut binding = 0;
    let entries = resources.map(|resource| {
        let entry = wgpu::BindGroupEntry { binding, resource };
        binding += 1;
        entry
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("2D radiance buffers"),
        layout,
        entries: &entries,
    })
}
