use zeph_rhi::{Frame, ResidentVisibilityInstances, VisibilityLodView, VisibilityView};

use super::RenderDevice;
use crate::visibility::{has_solid_ranges, temporal_cull_view};

pub(crate) fn temporal_pose_capacity(device: &wgpu::Device, candidates: usize) -> Option<u64> {
    let limits = device.limits();
    let pose_size = size_of::<[f32; 4]>() as u64;
    let capacity = limits
        .max_buffer_size
        .min(limits.max_storage_buffer_binding_size)
        / pose_size;
    let needed = candidates.max(1) as u64;
    (needed <= capacity).then(|| needed.next_power_of_two().min(capacity) * pose_size)
}

impl RenderDevice {
    pub(crate) fn indexed_pose_motion_supported(
        &self,
        frame: Frame<'_>,
        allow_static: bool,
    ) -> bool {
        let Some(batch) = frame
            .visibility
            .and_then(|batch| batch.resident_instances())
        else {
            return false;
        };
        let limits = self.device.limits();
        (allow_static || batch.has_motion_slots() || batch.has_camera_distances())
            && has_solid_ranges(frame.draws)
            && limits.max_bindings_per_bind_group >= 6
            && limits.max_storage_buffers_per_shader_stage
                >= if self.uses_visibility_compute(frame) {
                    3
                } else {
                    1
                }
            && self
                .adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::VERTEX_STORAGE)
            && temporal_pose_capacity(&self.device, batch.len()).is_some()
    }

    pub(crate) fn pack_previous_indexed_poses(
        &self,
        frame: Frame<'_>,
        previous_slots: &ResidentVisibilityInstances,
        previous_eye: &[f32; 4],
        previous_lod_view: Option<VisibilityLodView>,
        visualize_motion: bool,
        poses: &mut Vec<[f32; 4]>,
    ) {
        poses.clear();
        if self.uses_visibility_compute(frame) {
            poses.extend(
                previous_slots
                    .iter()
                    .map(|instance| instance.center_half_size),
            );
        } else {
            let batch = frame.visibility.unwrap();
            let resident = batch.resident_instances().unwrap();
            if let Some(((old_view, new_view), mesh)) = previous_lod_view
                .zip(batch.lod_view())
                .zip(batch.mesh())
                .filter(|(_, mesh)| !mesh.draw_group_ends().is_empty())
            {
                let old_frustum =
                    VisibilityView::new(old_view.clip_from_world()).and_then(|view| {
                        if visualize_motion {
                            Ok(view)
                        } else {
                            temporal_cull_view(view, old_view.extent())
                        }
                    });
                let classifiers = (0..resident.group_ends().len())
                    .map(|group| {
                        (
                            old_view.classifier_for_group(mesh, group),
                            new_view.classifier_for_group(mesh, group),
                        )
                    })
                    .collect::<Vec<_>>();
                poses.extend(self.visibility.direct_visible_ids().iter().map(|&id| {
                    let (before, after) = &classifiers[resident.group_for_slot(id)];
                    let index = id as usize;
                    let instance = previous_slots.instance(index);
                    if old_frustum
                        .as_ref()
                        .is_ok_and(|view| view.contains(instance))
                        && previous_slots.camera_distance_visible(index, previous_eye)
                        && before(instance) == after(resident.instance(index))
                    {
                        instance.center_half_size
                    } else {
                        [0.0; 4]
                    }
                }));
                pack_basis_tail(previous_slots, self.visibility.direct_visible_ids(), poses);
                return;
            }
            let previous_lod = previous_lod_view
                .zip(batch.mesh())
                .map(|(view, mesh)| view.classifier(mesh));
            let current_lod = batch
                .lod_view()
                .zip(batch.mesh())
                .map(|(view, mesh)| view.classifier(mesh));
            poses.extend(self.visibility.direct_visible_ids().iter().map(|&id| {
                let id = id as usize;
                let previous = previous_slots.instance(id);
                let before = previous_lod.as_ref().map_or(0, |select| select(previous));
                let after = current_lod
                    .as_ref()
                    .map_or(0, |select| select(resident.instance(id)));
                // Zero half-size denotes an instance with incompatible topology history.
                if before == after && previous_slots.camera_distance_visible(id, previous_eye) {
                    previous.center_half_size
                } else {
                    [0.0; 4]
                }
            }));
            pack_basis_tail(previous_slots, self.visibility.direct_visible_ids(), poses);
        }
    }
}

fn pack_basis_tail(
    previous: &ResidentVisibilityInstances,
    visible: &[u32],
    poses: &mut Vec<[f32; 4]>,
) {
    if previous.bases().is_empty() {
        return;
    }
    for (index, &slot) in visible.iter().enumerate() {
        if poses[index][3] > 0.0
            && let Some(basis) = previous.basis(slot as usize)
        {
            // A negative fourth component points past the packed pose rows to three basis columns.
            poses[index][3] = -((poses.len() + 1) as f32);
            poses.extend(basis.vertex_columns());
        }
    }
}
