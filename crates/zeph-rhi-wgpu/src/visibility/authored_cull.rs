use anyhow::Result;
use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{BufferUpdate, Draw, VisibilityFrame};

use super::{cull::WORKGROUP_SIZE, lod_cull::bind_cull_buffers};
use crate::gpu_errors;

pub(super) fn wide(batch: VisibilityFrame<'_>) -> bool {
    batch
        .mesh()
        .is_some_and(|mesh| mesh.wide_indices().is_some())
}

pub(super) fn supported(device: &wgpu::Device, batch: VisibilityFrame<'_>) -> bool {
    eligible(batch)
        && supports_groups(
            &device.limits(),
            device.features(),
            batch.mesh().unwrap().draw_group_ends().len(),
        )
}

fn eligible(batch: VisibilityFrame<'_>) -> bool {
    batch.camera_occlusion().is_empty()
        && !batch.may_use_script_bases()
        && !batch.has_deforming_geometry()
        && batch.lod_view().is_none()
        && batch.resident_instances().is_some_and(|resident| {
            !resident.group_ends().is_empty()
                && !resident.has_camera_distances()
                && resident.bases().is_empty()
                && !resident.has_inactive_slots()
        })
}

fn supports_groups(limits: &wgpu::Limits, features: wgpu::Features, count: usize) -> bool {
    features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE)
        && limits.max_storage_buffers_per_shader_stage >= 5
        && limits.max_bindings_per_bind_group > 7
        && (count as u32).div_ceil(WORKGROUP_SIZE) <= limits.max_compute_workgroups_per_dimension
        && (count * size_of::<[u32; 4]>()) as u64
            <= limits
                .max_buffer_size
                .min(limits.max_storage_buffer_binding_size)
}

#[derive(Default)]
pub(super) struct AuthoredCull {
    pipeline: Option<wgpu::ComputePipeline>,
    draws: Option<GroupDraws>,
}

struct GroupDraws {
    counted: Option<super::counted::Counted>,
    bindings: wgpu::BindGroup,
    arguments: wgpu::Buffer,
    groups: Vec<[u32; 4]>,
    parameters: Vec<[u32; 5]>,
}

impl GroupDraws {
    fn matches(&self, ends: &[u32], slots: &[u32], draws: &[Draw]) -> bool {
        self.groups.len() == ends.len()
            && self.parameters.len() == draws.len()
            && self
                .groups
                .iter()
                .zip(ends)
                .zip(slots)
                .all(|((span, &end), &slot)| span[1] == slot && span[3] == end)
            && self
                .parameters
                .iter()
                .zip(draws)
                .all(|(args, draw)| args[0] == draw.vertex_count && args[2] == draw.first_vertex)
    }
}

impl AuthoredCull {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        batch: VisibilityFrame<'_>,
        draws: &[Draw],
        [view, instances, visible, aggregate]: [&wgpu::Buffer; 4],
    ) -> Result<BufferUpdate> {
        let ends = batch.mesh().unwrap().draw_group_ends();
        let slots = batch.resident_instances().unwrap().group_ends();
        if self
            .draws
            .as_ref()
            .is_some_and(|prior| prior.matches(ends, slots, draws))
        {
            return Ok(BufferUpdate::Resident);
        }
        let mut groups = Vec::with_capacity(ends.len());
        let mut parameters = Vec::with_capacity(draws.len());
        let (mut slot, mut first) = (0, 0);
        for (&end, &limit) in ends.iter().zip(slots) {
            groups.push([slot, limit, first, end]);
            for draw in &draws[first as usize..end as usize] {
                parameters.push([draw.vertex_count, 0, draw.first_vertex, 0, slot]);
            }
            slot = limit;
            first = end;
        }
        self.draws = Some(gpu_errors(
            device,
            "creating authored visibility groups",
            || {
                let pipeline = self.pipeline.get_or_insert_with(|| create_pipeline(device));
                let spans = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Authored mesh group ranges"),
                    contents: bytemuck::cast_slice(&groups),
                    usage: Usage::STORAGE,
                });
                let arguments = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Authored mesh indirect draws"),
                    contents: bytemuck::cast_slice(&parameters),
                    usage: super::counted::argument_usage(),
                });
                let bindings = bind_cull_buffers(
                    device,
                    pipeline,
                    [
                        (0, view),
                        (2, instances),
                        (3, visible),
                        (4, aggregate),
                        (5, &arguments),
                        (7, &spans),
                    ],
                );
                GroupDraws {
                    counted: super::counted::Counted::new(device, &arguments, draws),
                    bindings,
                    arguments,
                    groups,
                    parameters,
                }
            },
        )?);
        Ok(BufferUpdate::Upload)
    }

    pub(super) fn arguments(&self) -> &wgpu::Buffer {
        &self.draws.as_ref().unwrap().arguments
    }

    pub(super) fn counted(&self) -> Option<&super::counted::Counted> {
        self.draws.as_ref()?.counted.as_ref()
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        aggregate: &wgpu::Buffer,
        timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let draws = self.draws.as_ref().unwrap();
        encoder.clear_buffer(aggregate, 4, Some(4));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Authored mesh frustum visibility"),
            timestamp_writes,
        });
        pass.set_pipeline(self.pipeline.as_ref().unwrap());
        pass.set_bind_group(0, &draws.bindings, &[]);
        pass.dispatch_workgroups((draws.groups.len() as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
        if let Some(counted) = &draws.counted {
            counted.encode(&mut pass);
        }
    }
}

fn create_pipeline(device: &wgpu::Device) -> wgpu::ComputePipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Authored visibility shader"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("../../shaders/visibility/cull.wgsl"),
                include_str!("../../shaders/visibility/authored_cull.wgsl"),
            )
            .into(),
        ),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("Authored visibility"),
        layout: None,
        module: &shader,
        entry_point: Some("cull_authored"),
        compilation_options: Default::default(),
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{
        ResidentVisibilityInstances, VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh,
        VisibilityView,
    };

    impl crate::visibility::Visibility {
        pub(crate) fn set_wide_culling(&mut self, enabled: bool) {
            self.wide_culling = enabled && !self.ray_shadows;
        }
    }

    #[test]
    fn authored_groups_require_first_instance_storage_and_dispatch_capacity() {
        let feature = wgpu::Features::INDIRECT_FIRST_INSTANCE;
        let mut limits = wgpu::Limits {
            max_compute_workgroups_per_dimension: 2,
            max_storage_buffers_per_shader_stage: 5,
            max_storage_buffer_binding_size: 128 * 16,
            ..wgpu::Limits::downlevel_defaults()
        };
        assert!(supports_groups(&limits, feature, 128));
        assert!(!supports_groups(&limits, wgpu::Features::empty(), 128));
        assert!(!supports_groups(&limits, feature, 129));
        limits.max_compute_workgroups_per_dimension = 3;
        assert!(!supports_groups(&limits, feature, 129));
        limits.max_storage_buffers_per_shader_stage = 4;
        assert!(!supports_groups(&limits, feature, 128));
    }

    #[test]
    fn authored_culling_accepts_motion_but_keeps_filtered_slots_on_cpu() -> Result<()> {
        let mesh = VisibilityMesh::new_authored(
            vec![
                VisibilityMaterialVertex {
                    normal_roughness: [0., 0., 1., 1.5],
                    ..Default::default()
                };
                3
            ],
            vec![0, 1, 2],
            vec![vec![3]],
        )?;
        let view = VisibilityView::new(std::array::from_fn(|i| {
            std::array::from_fn(|j| f32::from(i == j))
        }))?;
        let groups = vec![vec![VisibilityInstance {
            center_half_size: [0., 0., 0.5, 0.25],
            color: [1.; 4],
        }]];
        let fixed = ResidentVisibilityInstances::new_authored_groups(groups.clone())?;
        let batch = VisibilityFrame::with_mesh(view, &mesh, &fixed);
        assert!(eligible(batch));
        assert!(!eligible(batch.with_camera_occlusion(&[true])));
        assert!(!eligible(batch.with_script_bases(true)));
        assert!(!eligible(batch.with_deforming_geometry(true)));
        let mut limited = fixed.with_camera_distances(vec![Some(1.)])?;
        assert!(!eligible(VisibilityFrame::with_mesh(view, &mesh, &limited)));
        limited.set_camera_distance_filter(false);
        assert!(eligible(VisibilityFrame::with_mesh(view, &mesh, &limited)));
        let moving = ResidentVisibilityInstances::new_partitioned_authored_groups(groups, [0])?;
        assert!(eligible(VisibilityFrame::with_mesh(view, &mesh, &moving)));
        let hidden = moving.with_inactive_slots(&[0])?;
        assert!(!eligible(VisibilityFrame::with_mesh(view, &mesh, &hidden)));
        let restored = hidden.with_inactive_slots(&[])?;
        assert!(eligible(VisibilityFrame::with_mesh(view, &mesh, &restored)));
        Ok(())
    }
}
