use zeph_rhi::{
    Frame, ResidentVisibilityInstances, VisibilityBasis, VisibilityLodView, VisibilityView,
};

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
            pack_indirect_poses(previous_slots, poses);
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

fn pack_indirect_poses(previous: &ResidentVisibilityInstances, poses: &mut Vec<[f32; 4]>) {
    // Both indirect shaders recover the source slot from the compacted visible ID.
    poses.extend(previous.iter().map(|instance| instance.center_half_size));
    for (slot, basis) in previous.bases() {
        append_basis(poses, *slot, basis);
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
            append_basis(poses, index, basis);
        }
    }
}

fn append_basis(poses: &mut Vec<[f32; 4]>, index: usize, basis: &VisibilityBasis) {
    // A negative fourth component points past the packed pose rows to three basis columns.
    poses[index][3] = -((poses.len() + 1) as f32);
    poses.extend(basis.vertex_columns());
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{VisibilityBasisUpdate, VisibilityInstance};

    #[test]
    fn indirect_history_addresses_sparse_bases_by_source_slot() -> anyhow::Result<()> {
        let instances = [4.0, -0.5, 0.0, 0.5].map(|x| VisibilityInstance {
            center_half_size: [x, 0.0, 0.5, 0.5],
            color: [1.0; 4],
        });
        let rest = ResidentVisibilityInstances::new_authored_groups(vec![instances.to_vec()])?;
        let updates = [(1, 0.125), (3, -0.125)].map(|(slot, skew)| VisibilityBasisUpdate {
            slot,
            bounds: instances[slot].center_half_size,
            basis: Some(
                VisibilityBasis::from_columns([
                    [0.25, skew, 0.0],
                    [0.0, 0.25, 0.0],
                    [0.0, 0.0, 0.25],
                ])
                .unwrap(),
            ),
        });
        let previous = rest
            .with_motion_partition([1, 3])?
            .with_rest_basis_updates(&updates)?;
        assert!(rest.shares_authored_slot_order(&previous));
        let mut poses = Vec::new();
        pack_indirect_poses(&previous, &mut poses);
        assert_eq!(poses.len(), 4 + 3 * previous.bases().len());
        assert_eq!(poses[0], instances[0].center_half_size);
        assert_eq!(poses[2], instances[2].center_half_size);
        for (slot, tail) in [(1, 4), (3, 7)] {
            assert_eq!(poses[slot][..3], instances[slot].center_half_size[..3]);
            assert_eq!(poses[slot][3], -((tail + 1) as f32));
            assert_eq!(
                poses[tail..tail + 3],
                previous.basis(slot).unwrap().vertex_columns()
            );
        }
        Ok(())
    }
}
