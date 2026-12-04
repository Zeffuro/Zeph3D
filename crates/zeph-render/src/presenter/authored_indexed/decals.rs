use std::ops::Range;

use glam::Vec3;
use zeph_rhi::{AlphaMode, ResidentVisibilityInstances, VisibilityMesh, VisibilityMotionPartition};
use zeph_scene::EntityId;

use super::{
    AuthoredIndexed, IndexedPick, SurfaceMaterial, SurfaceRange,
    skin::{SkinGeometryKey, SkinPlacement},
};
use crate::presenter::decals::IndexedReceiver;

#[derive(Clone, Debug)]
pub(in crate::presenter) struct IndexedSkinReceiver {
    entity: EntityId,
    authored_order: Option<u32>,
    geometry: SkinGeometryKey,
    bounds: [u32; 4],
    slot: usize,
    indices: Range<usize>,
}

impl PartialEq for IndexedSkinReceiver {
    fn eq(&self, other: &Self) -> bool {
        // Spawned geometry can move to different packed slots without changing the projection.
        self.entity == other.entity
            && self.authored_order == other.authored_order
            && self.geometry == other.geometry
            && self.bounds == other.bounds
    }
}

impl AuthoredIndexed {
    pub(in crate::presenter) fn decal_instances(&self) -> &ResidentVisibilityInstances {
        self.rigid_prefab_instances()
    }

    pub(in crate::presenter) fn decal_rigid_revision(&self) -> u64 {
        self.decal_rigid_revision
    }

    pub(in crate::presenter) fn decal_wind_rest_revision(&self) -> u64 {
        self.wind.rest_revision
    }

    pub(in crate::presenter) fn has_decal_wind_receivers(&self) -> bool {
        !self.wind.is_empty()
    }

    pub(in crate::presenter) fn collect_decal_receivers(
        &self,
        center: Vec3,
        extent: Vec3,
        instances: &ResidentVisibilityInstances,
        moving_picks: Option<&[u32]>,
        mut emit: impl FnMut(IndexedReceiver),
    ) {
        let prefabs = self.prefab_picks();
        let mut visit = |order, pick: &IndexedPick| {
            if pick.skin.is_some() || !instances.slot_active(pick.slot) {
                return;
            }
            let bounds = instances.instance(pick.slot).center_half_size;
            if !overlaps_decal(bounds, center, extent)
                || opaque_decal_ranges(&self.ranges, &self.materials, &pick.indices)
                    .next()
                    .is_none()
            {
                return;
            }
            emit(IndexedReceiver {
                order,
                slot: pick.slot as u32,
                start: pick.indices.start as u32,
                end: pick.indices.end as u32,
            });
        };
        if let Some(moving_picks) = moving_picks {
            for &order in moving_picks {
                let index = order as usize;
                let pick = self
                    .picks
                    .get(index)
                    .unwrap_or_else(|| &prefabs[index - self.picks.len()]);
                visit(order, pick);
            }
        } else {
            for (order, pick) in self.picks.iter().chain(prefabs).enumerate() {
                visit(order as u32, pick);
            }
        }
    }

    pub(in crate::presenter) fn collect_moving_decal_picks(
        &self,
        partition: &VisibilityMotionPartition,
        moving_picks: &mut Vec<u32>,
    ) {
        moving_picks.extend(
            self.picks
                .iter()
                .chain(self.prefab_picks())
                .enumerate()
                .filter_map(|(order, pick)| {
                    (pick.skin.is_none() && partition.is_moving(pick.slot)).then_some(order as u32)
                }),
        );
    }

    pub(in crate::presenter) fn filter_wind_decal_picks(
        &self,
        moving_picks: &[u32],
        center: Vec3,
        extent: Vec3,
        reachable: &mut Vec<u32>,
    ) {
        reachable.extend(moving_picks.iter().copied().filter(|&order| {
            let Some(pick) = self.picks.get(order as usize) else {
                return true;
            };
            if pick.sway_extent == Vec3::ZERO {
                return true;
            }
            let [x, y, z, half] = self.wind.rest.instance(pick.slot).center_half_size;
            let rest = Vec3::new(x, y, z);
            let min = rest - pick.sway_extent;
            let max = rest + pick.sway_extent;
            (min - center)
                .max(center - max)
                .cmple(extent + Vec3::splat(half))
                .all()
        }));
    }

    pub(in crate::presenter) fn collect_skin_decal_receivers(
        &self,
        center: Vec3,
        extent: Vec3,
        eye: [f32; 4],
        output: &mut Vec<IndexedSkinReceiver>,
    ) {
        output.clear();
        let (_, materials, ranges) = self.draw_data();
        let instances = self.resident_instances();
        let mut visit = |authored_order, pick: &IndexedPick, skin: &SkinPlacement| {
            if !instances.slot_active(pick.slot) {
                return;
            }
            let bounds = instances.instance(pick.slot).center_half_size;
            if overlaps_decal(bounds, center, extent)
                && instances.camera_distance_visible(pick.slot, &eye)
                && opaque_decal_ranges(ranges, materials, &pick.indices)
                    .next()
                    .is_some()
            {
                output.push(IndexedSkinReceiver {
                    entity: pick.entity,
                    authored_order,
                    geometry: skin.geometry_key(),
                    bounds: bounds.map(f32::to_bits),
                    slot: pick.slot,
                    indices: pick.indices.clone(),
                });
            }
        };
        for (&order, skin) in self.skin_picks.iter().zip(&self.skins) {
            visit(Some(order as u32), &self.picks[order], skin);
        }
        for (pick, skin) in self.skinned_prefab_placements() {
            visit(None, pick, skin);
        }
    }

    pub(in crate::presenter) fn visit_decal_triangles<'a>(
        &self,
        receivers: impl Iterator<Item = &'a IndexedReceiver>,
        instances: &ResidentVisibilityInstances,
        emit: impl FnMut([Vec3; 3], bool) -> bool,
    ) {
        visit_opaque_triangles(
            &self.mesh,
            &self.materials,
            &self.ranges,
            instances,
            receivers.map(|receiver| {
                (
                    receiver.slot as usize,
                    receiver.start as usize..receiver.end as usize,
                )
            }),
            emit,
        );
    }

    pub(in crate::presenter) fn visit_skin_decal_triangles(
        &self,
        receivers: &[IndexedSkinReceiver],
        emit: impl FnMut([Vec3; 3], bool) -> bool,
    ) {
        let (mesh, materials, ranges) = self.draw_data();
        visit_opaque_triangles(
            mesh,
            materials,
            ranges,
            self.resident_instances(),
            receivers
                .iter()
                .map(|receiver| (receiver.slot, receiver.indices.clone())),
            emit,
        );
    }
}

fn overlaps_decal([x, y, z, half]: [f32; 4], center: Vec3, extent: Vec3) -> bool {
    (Vec3::new(x, y, z) - center)
        .abs()
        .cmple(extent + Vec3::splat(half))
        .all()
}

fn opaque_decal_ranges<'a>(
    ranges: &'a [SurfaceRange],
    materials: &'a [SurfaceMaterial],
    indices: &'a Range<usize>,
) -> impl Iterator<Item = Range<usize>> + 'a {
    let first = ranges.partition_point(|range| range.end as usize <= indices.start);
    ranges[first..]
        .iter()
        .take_while(|range| (range.start as usize) < indices.end)
        .filter(|range| materials[range.kind.material()].definition.alpha_mode == AlphaMode::Opaque)
        .map(|range| {
            (range.start as usize).max(indices.start)..(range.end as usize).min(indices.end)
        })
}

fn visit_opaque_triangles(
    mesh: &VisibilityMesh,
    materials: &[SurfaceMaterial],
    ranges: &[SurfaceRange],
    instances: &ResidentVisibilityInstances,
    receivers: impl Iterator<Item = (usize, Range<usize>)>,
    mut emit: impl FnMut([Vec3; 3], bool) -> bool,
) {
    let (Some(indices), Some(mut vertex)) = (mesh.wide_indices(), mesh.material_vertex_reader())
    else {
        return;
    };
    for (slot, span) in receivers {
        let instance = instances.instance(slot);
        let basis = instances.basis(slot);
        for range in opaque_decal_ranges(ranges, materials, &span) {
            for triangle in indices[range].as_chunks::<3>().0 {
                let vertices = triangle.map(|index| vertex(index as usize));
                let front_only = vertices[0].surface[3] == 1.0;
                let points = vertices.map(|vertex| {
                    Vec3::from_array(instance.world_position(vertex.position, basis))
                });
                if !emit(points, front_only) {
                    return;
                }
            }
        }
    }
}
