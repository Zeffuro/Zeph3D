use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use wgpu::BufferUsages;
use zeph_rhi::radiance_3d::{Plan, SCATTER_SHADER};

use crate::{gpu_errors, radiance_3d::Compute};

const SCATTER_LANES: u32 = 64;
pub(crate) const VERTEX_STRIDE: u64 = size_of::<[f32; 4]>() as u64;

pub(crate) struct ShadeCache {
    compute: Compute,
    scatter: wgpu::ComputePipeline,
    vertices: Option<Vertices>,
    pending: bool,
}

struct Vertices {
    plan: Arc<Plan>,
    resolved: wgpu::Buffer,
    map: wgpu::Buffer,
    output: wgpu::Buffer,
    group: wgpu::BindGroup,
    groups: u32,
}

impl ShadeCache {
    pub(super) fn new(device: &wgpu::Device) -> Result<Self> {
        let compute = Compute::new(device, true)?;
        let scatter = gpu_errors(device, "creating wgpu 3D radiance scatter", || {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("3D radiance scatter shader"),
                source: wgpu::ShaderSource::Wgsl(SCATTER_SHADER.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("3D radiance scatter"),
                layout: None,
                module: &module,
                entry_point: Some("scatter"),
                compilation_options: Default::default(),
                cache: None,
            })
        })?;
        Ok(Self {
            compute,
            scatter,
            vertices: None,
            pending: false,
        })
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plan: &Arc<Plan>,
    ) -> Result<()> {
        let count = u32::try_from(plan.receiver_map().len())?;
        let groups = count.div_ceil(SCATTER_LANES);
        let limits = device.limits();
        let scatter_size = plan.indexed_lookup_offset();
        let lookup = bytemuck::cast_slice(plan.indexed_lookup_words());
        let output_size = scatter_size + lookup.len() as u64;
        ensure!(
            (1..=limits.max_compute_workgroups_per_dimension).contains(&groups)
                && output_size
                    <= limits
                        .max_buffer_size
                        .min(limits.max_storage_buffer_binding_size),
            "3D radiance scatter exceeds wgpu device limits"
        );
        if !self.compute.prepare(device, queue, plan)? && self.matches(plan) {
            return Ok(());
        }
        self.pending = false;
        let previous = self.vertices.take();
        self.vertices = Some(gpu_errors(
            device,
            "preparing wgpu 3D radiance scatter",
            || {
                let receiver_map = bytemuck::cast_slice(plan.receiver_map());
                let resolved = self
                    .compute
                    .output()
                    .expect("prepared 3D radiance receivers");
                let (map, output, group) = match previous.filter(|old| {
                    old.output.size() == output_size && old.map.size() == receiver_map.len() as u64
                }) {
                    Some(old) => (
                        old.map,
                        old.output,
                        (&old.resolved == resolved).then_some(old.group),
                    ),
                    None => (
                        device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("3D radiance vertex receiver map"),
                            size: receiver_map.len() as u64,
                            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }),
                        device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("3D radiance vertex lighting"),
                            size: output_size,
                            usage: BufferUsages::STORAGE
                                | BufferUsages::VERTEX
                                | BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }),
                        None,
                    ),
                };
                let group = group.unwrap_or_else(|| {
                    let entries = [
                        (0, resolved.as_entire_binding()),
                        (1, map.as_entire_binding()),
                        (
                            2,
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &output,
                                offset: 0,
                                size: wgpu::BufferSize::new(scatter_size),
                            }),
                        ),
                    ]
                    .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource });
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("3D radiance scatter buffers"),
                        layout: &self.scatter.get_bind_group_layout(0),
                        entries: &entries,
                    })
                });
                queue.write_buffer(&map, 0, receiver_map);
                if !lookup.is_empty() {
                    queue.write_buffer(&output, scatter_size, lookup);
                }
                Vertices {
                    plan: Arc::clone(plan),
                    resolved: resolved.clone(),
                    map,
                    output,
                    group,
                    groups,
                }
            },
        )?);
        Ok(())
    }

    pub(super) fn indexed_output(&self, plan: &Arc<Plan>) -> Option<&wgpu::Buffer> {
        self.vertices
            .as_ref()
            .filter(|vertices| {
                Arc::ptr_eq(&vertices.plan, plan) && !plan.indexed_lookup_words().is_empty()
            })
            .map(|vertices| &vertices.output)
    }

    pub(super) fn discard_recording(&mut self) {
        self.pending = false;
    }

    pub(crate) fn record(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: &Arc<Plan>,
    ) -> Result<wgpu::Buffer> {
        let vertices = self
            .vertices
            .as_ref()
            .filter(|vertices| Arc::ptr_eq(&vertices.plan, plan))
            .context("3D radiance vertex lighting was not prepared for this plan")?;
        if self.compute.record(encoder)? {
            gpu_errors(device, "recording wgpu 3D radiance scatter", || {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("3D radiance scatter"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.scatter);
                pass.set_bind_group(0, &vertices.group, &[]);
                pass.dispatch_workgroups(vertices.groups, 1, 1);
            })?;
            self.pending = true;
        }
        Ok(vertices.output.clone())
    }

    pub(super) fn pending_for(&self, plan: &Arc<Plan>) -> bool {
        self.pending && self.matches(plan)
    }

    pub(super) fn mark_submitted(&mut self, plan: &Arc<Plan>) {
        if self.pending_for(plan) {
            self.compute.mark_submitted();
            self.pending = false;
        }
    }

    fn matches(&self, plan: &Arc<Plan>) -> bool {
        self.vertices
            .as_ref()
            .is_some_and(|vertices| Arc::ptr_eq(&vertices.plan, plan))
    }
}

#[cfg(test)]
mod tests {
    use zeph_rhi::{LightingVertex, radiance_3d::Buffer};

    use super::*;

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn wgpu_radiance_reuses_scatter_bindings_when_site_occupancy_shrinks() -> Result<()> {
        let _gpu = crate::NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let instance =
            crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
        let adapter = crate::request_adapter(&instance, None)?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
        let make_plan = |left| -> Result<_> {
            let vertices =
                [[left, 0.0, 0.0], [left + 0.06, 0.0, 0.0], [left, 0.0, 0.06]].map(|position| {
                    LightingVertex {
                        position,
                        normal: [0.0, 1.0, 0.0],
                        albedo_metallic: [1.0, 0.5, 0.0, 0.0],
                        roughness: 0.8,
                        emission: 1.0,
                    }
                });
            Ok(Arc::new(Plan::from_flat_vertices(&vertices, 64)?.unwrap()))
        };
        let wide = make_plan(0.18)?;
        let narrow = make_plan(0.05)?;
        assert!(wide.buffer_size(Buffer::Tallies) > narrow.buffer_size(Buffer::Tallies));
        let mut cache = ShadeCache::new(&device)?;
        cache.prepare(&device, &queue, &wide)?;
        let group = cache.vertices.as_ref().unwrap().group.clone();
        cache.prepare(&device, &queue, &narrow)?;
        let ready = cache.vertices.as_ref().unwrap();
        assert_eq!(ready.group, group);
        assert!(Arc::ptr_eq(&ready.plan, &narrow));
        Ok(())
    }
}
