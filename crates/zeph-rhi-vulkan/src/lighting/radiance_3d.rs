mod indexed;
#[cfg(test)]
mod tests;

use std::{
    ffi::{CStr, CString},
    rc::Rc,
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use ash::vk::{
    self, AccessFlags2 as Access, BufferUsageFlags as Usage, PipelineStageFlags2 as Stage,
};
use zeph_rhi::{
    AntiAliasing, LightingFrame,
    radiance_3d::{Buffer, Plan, Stage as ComputeStage},
};

use crate::{
    buffer::{BufferMemory, HostBuffer},
    context::Gpu,
    pipeline::Pipeline,
};

use super::{Bindings, geometry::radiance_pipeline};
use indexed::IndexedBindings;

const STAGE_COUNT: usize = ComputeStage::ALL.len() + 1;
const BUFFER_COUNT: usize = Buffer::ALL.len() + 2;
const SCENE: usize = Buffer::Scene as usize;
const PACKET: usize = Buffer::Packet as usize;
const MAP: usize = Buffer::ALL.len();
const EXPANDED: usize = MAP + 1;
pub(super) const VERTEX_STRIDE: u32 = 16;
const STORAGE: vk::DescriptorType = vk::DescriptorType::STORAGE_BUFFER;
const COMPUTE_ACCESS: Access =
    Access::from_raw(Access::SHADER_STORAGE_READ.as_raw() | Access::SHADER_STORAGE_WRITE.as_raw());

pub(super) struct Radiance {
    workload: Option<Workload>,
    shade: [Option<Pipeline>; 2],
    indexed: Option<IndexedBindings>,
    compute: Vec<ComputePipeline>,
    limits: vk::PhysicalDeviceLimits,
}

impl Radiance {
    pub fn new(gpu: &Rc<Gpu>) -> Result<Self> {
        let limits = gpu.physical_limits();
        ensure!(
            gpu.has_compute_queue()
                && limits.max_compute_work_group_invocations >= 128
                && limits.max_compute_work_group_size[0] >= 128
                && limits.max_per_stage_descriptor_storage_buffers >= 4
                && limits.max_descriptor_set_storage_buffers >= 4,
            "Vulkan device cannot execute 3D radiance cascades"
        );
        let mut compute = Vec::with_capacity(STAGE_COUNT);
        for stage in ComputeStage::ALL {
            let shader: &[u8] = match stage {
                ComputeStage::Spatial | ComputeStage::Resolve => {
                    include_bytes!(concat!(env!("OUT_DIR"), "/radiance_reconstruct_3d.spv"))
                }
                _ => include_bytes!(concat!(env!("OUT_DIR"), "/radiance_cache_3d.spv")),
            };
            let entry = CString::new(stage.entry(true))?;
            compute.push(
                ComputePipeline::new(
                    gpu,
                    stage
                        .bindings()
                        .iter()
                        .map(|&(binding, role)| (binding, role as usize)),
                    shader,
                    &entry,
                )
                .with_context(|| format!("create Vulkan 3D radiance stage {entry:?}"))?,
            );
        }
        compute.push(
            ComputePipeline::new(
                gpu,
                [(0, Buffer::Lighting as usize), (1, MAP), (2, EXPANDED)],
                include_bytes!(concat!(env!("OUT_DIR"), "/radiance_scatter_3d.spv")),
                c"scatter",
            )
            .context("create Vulkan 3D radiance scatter stage")?,
        );
        Ok(Self {
            workload: None,
            shade: [None, None],
            indexed: None,
            compute,
            limits,
        })
    }

    pub fn prepare(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &Bindings,
        frame: LightingFrame<'_>,
        aa: AntiAliasing,
    ) -> Result<()> {
        let plan = frame.radiance_3d.expect("3D radiance was selected");
        let receiver_map = plan.receiver_map();
        let count = receiver_map.len();
        let lookup = plan.indexed_lookup_words();
        ensure!(
            plan.flat_vertex_count() as usize == frame.vertices.len(),
            "Vulkan 3D radiance receiver map does not match the flat vertex stream"
        );
        let ao = frame.uses_ao();
        let shade = &mut self.shade[usize::from(ao)];
        if shade.is_none() {
            *shade = Some(
                radiance_pipeline(gpu.clone(), bindings, aa, ao)
                    .context("create Vulkan HDR radiance shade pipeline")?,
            );
        }
        if !lookup.is_empty() && self.indexed.is_none() {
            self.indexed = Some(IndexedBindings::new(gpu, bindings.uniform)?);
        }
        if self
            .workload
            .as_ref()
            .and_then(|workload| workload.plan.as_ref())
            .is_some_and(|resident| Arc::ptr_eq(resident, plan))
        {
            return Ok(());
        }
        let storage_limit = u64::from(self.limits.max_storage_buffer_range);
        let previous = self
            .workload
            .as_ref()
            .map(|workload| std::array::from_fn(|i| workload.sizes[i] as u64));
        let compute_sizes = plan.buffer_capacities(previous, storage_limit);
        let sizes = std::array::from_fn(|i| match i {
            MAP => size_of_val(receiver_map) as u64,
            EXPANDED => plan.indexed_lookup_offset() + size_of_val(lookup) as u64,
            _ => compute_sizes[i],
        });
        let dispatch = std::array::from_fn(|i| {
            ComputeStage::ALL.get(i).map_or_else(
                || (count as u32).div_ceil(64),
                |stage| plan.groups(*stage, true),
            )
        });
        ensure!(
            sizes
                .iter()
                .all(|&size| (1..=storage_limit).contains(&size))
                && dispatch
                    .iter()
                    .all(|count| (1..=self.limits.max_compute_work_group_count[0]).contains(count)),
            "Vulkan 3D radiance workload exceeds device limits"
        );
        let [header, tail] = plan.packet_uploads();
        let data = [
            (SCENE, 0, plan.scene_words()),
            (PACKET, header.0, header.1),
            (PACKET, tail.0, tail.1),
            (MAP, 0, receiver_map),
            (EXPANDED, plan.indexed_lookup_offset(), lookup),
        ];
        let upload_bytes: usize = data.iter().map(|(_, _, words)| size_of_val(*words)).sum();
        let sizes = sizes.map(|size| size as usize);
        let rebuild = self
            .workload
            .as_ref()
            .is_none_or(|workload| workload.sizes != sizes);
        if rebuild {
            self.workload = Some(Workload::new(gpu, sizes, upload_bytes, &self.compute)?);
        }
        let workload = self
            .workload
            .as_mut()
            .expect("allocated 3D radiance workload");
        if upload_bytes > workload.upload.allocation().size {
            workload.upload = upload_buffer(gpu, upload_bytes)?;
        }
        if rebuild && !lookup.is_empty() {
            self.indexed
                .as_ref()
                .expect("prepared indexed radiance descriptors")
                .bind_field(&workload.storage[EXPANDED]);
        }
        workload.prepare(plan, data, dispatch)?;
        Ok(())
    }

    pub fn shade(&self, ao: bool) -> (&Pipeline, vk::Buffer) {
        let workload = self
            .workload
            .as_ref()
            .expect("prepared 3D radiance workload");
        let shade = self.shade[usize::from(ao)]
            .as_ref()
            .expect("prepared 3D radiance shader");
        (shade, workload.storage[EXPANDED].handle)
    }

    pub fn indexed_bindings(&self) -> Option<(vk::DescriptorSetLayout, vk::DescriptorSet)> {
        let plan = self.workload.as_ref()?.plan.as_ref()?;
        if plan.indexed_lookup_words().is_empty() {
            return None;
        }
        let indexed = self.indexed.as_ref()?;
        Some((indexed.layout, indexed.set))
    }

    pub fn record(&self, device: &ash::Device, cmd: vk::CommandBuffer) {
        let workload = self
            .workload
            .as_ref()
            .expect("prepared 3D radiance workload");
        let Some(build) = &workload.pending else {
            return;
        };
        if workload.previously_submitted {
            barrier(
                device,
                cmd,
                Stage::COPY
                    | Stage::COMPUTE_SHADER
                    | Stage::VERTEX_ATTRIBUTE_INPUT
                    | Stage::VERTEX_SHADER,
                Access::TRANSFER_WRITE | COMPUTE_ACCESS | Access::VERTEX_ATTRIBUTE_READ,
                Stage::COPY | Stage::COMPUTE_SHADER,
                Access::TRANSFER_WRITE | COMPUTE_ACCESS,
            );
        }
        for (index, copy) in build.copies.into_iter().filter(|(_, copy)| copy.size != 0) {
            unsafe {
                device.cmd_copy_buffer(
                    cmd,
                    workload.upload.handle(),
                    workload.storage[index].handle,
                    &[copy],
                );
            }
        }
        barrier(
            device,
            cmd,
            Stage::COPY,
            Access::TRANSFER_WRITE,
            Stage::COMPUTE_SHADER,
            COMPUTE_ACCESS,
        );
        for (index, ((compute, &set), groups)) in self
            .compute
            .iter()
            .zip(&workload.sets)
            .zip(build.dispatch)
            .enumerate()
        {
            unsafe {
                device.cmd_bind_pipeline(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    compute.pipeline.handle,
                );
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    compute.pipeline.layout,
                    0,
                    &[set],
                    &[],
                );
                device.cmd_dispatch(cmd, groups, 1, 1);
            }
            if index + 1 < STAGE_COUNT {
                barrier(
                    device,
                    cmd,
                    Stage::COMPUTE_SHADER,
                    Access::SHADER_STORAGE_WRITE,
                    Stage::COMPUTE_SHADER,
                    COMPUTE_ACCESS,
                );
            }
        }
        let (source, written, target, read) = if build.copies[4].1.size != 0 {
            (
                Stage::COMPUTE_SHADER | Stage::COPY,
                Access::SHADER_STORAGE_WRITE | Access::TRANSFER_WRITE,
                Stage::VERTEX_ATTRIBUTE_INPUT | Stage::VERTEX_SHADER,
                Access::VERTEX_ATTRIBUTE_READ | Access::SHADER_STORAGE_READ,
            )
        } else {
            (
                Stage::COMPUTE_SHADER,
                Access::SHADER_STORAGE_WRITE,
                Stage::VERTEX_ATTRIBUTE_INPUT,
                Access::VERTEX_ATTRIBUTE_READ,
            )
        };
        barrier(device, cmd, source, written, target, read);
    }

    pub fn on_submit(&mut self) {
        let workload = self
            .workload
            .as_mut()
            .expect("prepared 3D radiance workload");
        workload.pending = None;
        workload.previously_submitted = true;
    }
}

struct ComputePipeline {
    descriptor_layout: vk::DescriptorSetLayout,
    pipeline: Pipeline,
    bindings: Vec<(u32, usize)>,
    gpu: Rc<Gpu>,
}

impl ComputePipeline {
    fn new(
        gpu: &Rc<Gpu>,
        bindings: impl IntoIterator<Item = (u32, usize)>,
        shader: &[u8],
        entry: &CStr,
    ) -> Result<Self> {
        let bindings: Vec<_> = bindings.into_iter().collect();
        let entries: Vec<_> = bindings
            .iter()
            .map(|&(binding, _)| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(binding)
                    .descriptor_type(STORAGE)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)
            })
            .collect();
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&entries);
        let descriptor_layout = unsafe { gpu.device.create_descriptor_set_layout(&info, None) }?;
        match Pipeline::compute(gpu.clone(), descriptor_layout, shader, entry) {
            Ok(pipeline) => Ok(Self {
                descriptor_layout,
                pipeline,
                bindings,
                gpu: gpu.clone(),
            }),
            Err(error) => {
                unsafe {
                    gpu.device
                        .destroy_descriptor_set_layout(descriptor_layout, None)
                };
                Err(error)
            }
        }
    }
}

impl Drop for ComputePipeline {
    fn drop(&mut self) {
        unsafe {
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.descriptor_layout, None)
        };
    }
}

struct Build {
    copies: [(usize, vk::BufferCopy); 5],
    dispatch: [u32; STAGE_COUNT],
}

struct Workload {
    pool: vk::DescriptorPool,
    sets: Vec<vk::DescriptorSet>,
    storage: Vec<BufferMemory>,
    upload: HostBuffer,
    sizes: [usize; BUFFER_COUNT],
    plan: Option<Arc<Plan>>,
    pending: Option<Build>,
    previously_submitted: bool,
    gpu: Rc<Gpu>,
}

impl Workload {
    fn new(
        gpu: &Rc<Gpu>,
        sizes: [usize; BUFFER_COUNT],
        upload_bytes: usize,
        pipelines: &[ComputePipeline],
    ) -> Result<Self> {
        let storage = sizes
            .into_iter()
            .enumerate()
            .map(|(index, size)| {
                let extra = match index {
                    EXPANDED if sizes[EXPANDED] > expanded_prefix_bytes(sizes[MAP]) => {
                        Usage::VERTEX_BUFFER | Usage::TRANSFER_DST
                    }
                    EXPANDED => Usage::VERTEX_BUFFER,
                    SCENE | PACKET | MAP => Usage::TRANSFER_DST,
                    _ => Usage::empty(),
                };
                BufferMemory::new(
                    gpu.clone(),
                    size,
                    Usage::STORAGE_BUFFER | extra,
                    vk::MemoryPropertyFlags::empty(),
                    vk::MemoryPropertyFlags::DEVICE_LOCAL,
                )
            })
            .collect::<Result<Vec<_>>>()
            .context("allocate Vulkan 3D radiance storage")?;
        let upload = upload_buffer(gpu, upload_bytes)?;
        let layouts: Vec<_> = pipelines
            .iter()
            .map(|pipeline| pipeline.descriptor_layout)
            .collect();
        let sizes_pool = [vk::DescriptorPoolSize::default()
            .ty(STORAGE)
            .descriptor_count(
                pipelines
                    .iter()
                    .map(|pipeline| pipeline.bindings.len() as u32)
                    .sum(),
            )];
        let pool = vk::DescriptorPoolCreateInfo::default()
            .max_sets(layouts.len() as u32)
            .pool_sizes(&sizes_pool);
        let mut workload = Self {
            pool: unsafe { gpu.device.create_descriptor_pool(&pool, None) }?,
            sets: Vec::new(),
            storage,
            upload,
            sizes,
            plan: None,
            pending: None,
            previously_submitted: false,
            gpu: gpu.clone(),
        };
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(workload.pool)
            .set_layouts(&layouts);
        workload.sets = unsafe { gpu.device.allocate_descriptor_sets(&info) }?;
        let buffers: Vec<_> = workload
            .storage
            .iter()
            .enumerate()
            .map(|(index, buffer)| {
                let range = if index == EXPANDED {
                    expanded_prefix_bytes(sizes[MAP])
                } else {
                    buffer.size
                };
                vk::DescriptorBufferInfo::default()
                    .buffer(buffer.handle)
                    .range(range as u64)
            })
            .collect();
        let writes: Vec<_> = workload
            .sets
            .iter()
            .zip(pipelines)
            .flat_map(|(&set, pipeline)| {
                let buffers = &buffers;
                pipeline.bindings.iter().map(move |&(binding, index)| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(binding)
                        .descriptor_type(STORAGE)
                        .buffer_info(std::slice::from_ref(&buffers[index]))
                })
            })
            .collect();
        unsafe { gpu.device.update_descriptor_sets(&writes, &[]) };
        Ok(workload)
    }

    fn prepare(
        &mut self,
        plan: &Arc<Plan>,
        data: [(usize, u64, &[u32]); 5],
        dispatch: [u32; STAGE_COUNT],
    ) -> Result<()> {
        self.plan = None;
        self.pending = None;
        self.upload
            .write(&data.map(|(_, _, words)| bytemuck::cast_slice(words)))
            .context("write Vulkan 3D radiance upload buffer")?;
        let mut source = 0;
        let copies = data.map(|(index, destination, words)| {
            let size = size_of_val(words) as u64;
            let copy = vk::BufferCopy::default()
                .src_offset(source)
                .dst_offset(destination)
                .size(size);
            source += size;
            (index, copy)
        });
        self.plan = Some(Arc::clone(plan));
        self.pending = Some(Build { dispatch, copies });
        Ok(())
    }
}

fn upload_buffer(gpu: &Rc<Gpu>, bytes: usize) -> Result<HostBuffer> {
    HostBuffer::new(
        gpu.clone(),
        bytes.next_power_of_two(),
        Usage::TRANSFER_SRC,
        vk::MemoryPropertyFlags::HOST_COHERENT,
    )
    .context("allocate Vulkan 3D radiance upload buffer")
}

fn expanded_prefix_bytes(map_bytes: usize) -> usize {
    map_bytes / size_of::<u32>() * VERTEX_STRIDE as usize
}

impl Drop for Workload {
    fn drop(&mut self) {
        unsafe { self.gpu.device.destroy_descriptor_pool(self.pool, None) };
    }
}

fn barrier(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    src_stage: Stage,
    src_access: Access,
    dst_stage: Stage,
    dst_access: Access,
) {
    let barrier = vk::MemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(src_access)
        .dst_stage_mask(dst_stage)
        .dst_access_mask(dst_access);
    unsafe {
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().memory_barriers(&[barrier]),
        );
    }
}
