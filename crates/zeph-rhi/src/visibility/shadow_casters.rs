mod receiver;

use std::ops::Range;

use crate::{
    LightingFrame, LocalShadowUpdate, MAX_LOCAL_SHADOW_FACES, ResidentVisibilityInstances,
    VisibilityInstance,
};

use super::{VisibilityGroupRanges, VisibilityView};
use receiver::{MAX_RECEIVER_PLANES, Receiver};

pub const INDEXED_SHADOW_TILES: usize = 2 + MAX_LOCAL_SHADOW_FACES;
const LEAF_SIZE: usize = 16;
const LIGHT_PLANES: usize = 6;
const ALL_PLANES: u32 = (1 << LIGHT_PLANES) - 1;
type Matrix = [[f32; 4]; 4];

#[derive(Default)]
pub struct IndexedShadowCasters {
    resident: Option<ResidentVisibilityInstances>,
    tree: CasterTree,
    tiles: [Tile; INDEXED_SHADOW_TILES],
    static_tiles: [Tile; MAX_LOCAL_SHADOW_FACES],
    moving_local: bool,
    seeding: bool,
    selected: Vec<u32>,
}

#[derive(Clone, Copy)]
pub struct IndexedShadowCastersTile<'a> {
    pub revision: u64,
    pub instances: &'a [VisibilityInstance],
    pub all_resident: bool,
    pub source_slots: Option<&'a [u32]>,
    pub group_ranges: Option<&'a VisibilityGroupRanges>,
}

#[derive(Default)]
struct Tile {
    clip: Option<Matrix>,
    receiver: Option<Receiver>,
    revision: u64,
    all_resident: bool,
    ids: Vec<u32>,
    instances: Vec<VisibilityInstance>,
    groups: Option<VisibilityGroupRanges>,
}

impl IndexedShadowCasters {
    pub fn prepare(
        &mut self,
        resident: &ResidentVisibilityInstances,
        lighting: &LightingFrame<'_>,
    ) {
        self.prepare_with_receiver(resident, lighting, None);
    }

    pub fn prepare_with_receiver(
        &mut self,
        resident: &ResidentVisibilityInstances,
        lighting: &LightingFrame<'_>,
        camera: Option<VisibilityView>,
    ) {
        self.prepare_with_local_update(resident, lighting, camera, LocalShadowUpdate::Redraw);
    }

    pub fn prepare_with_local_update(
        &mut self,
        resident: &ResidentVisibilityInstances,
        lighting: &LightingFrame<'_>,
        camera: Option<VisibilityView>,
        update: LocalShadowUpdate,
    ) {
        let instances = resident.as_slice();
        let partition = resident
            .motion_partition()
            .filter(|_| matches!(update, LocalShadowUpdate::Seed | LocalShadowUpdate::Restore));
        let moving_changed = self.moving_local != partition.is_some();
        if update != LocalShadowUpdate::Reuse {
            self.moving_local = partition.is_some();
        }
        self.seeding = update == LocalShadowUpdate::Seed && partition.is_some();
        let new_resident = self
            .resident
            .as_ref()
            .is_none_or(|old| !old.same_allocation(resident));
        let same_motion_slots = self
            .resident
            .as_ref()
            .is_some_and(|old| old.same_motion_layout(resident));
        if new_resident {
            if same_motion_slots
                || self
                    .resident
                    .as_ref()
                    .is_some_and(|old| can_refit_grouped_bounds(old, resident))
            {
                zeph_profile::scope!("indexed shadow tree refit");
                self.tree.refit(instances);
            } else {
                zeph_profile::scope!("indexed shadow tree build");
                self.tree.rebuild(instances);
            }
            self.resident = Some(resident.clone());
        }
        let uniforms = &lighting.uniforms;
        let directional = lighting.needs_directional_shadow_depth();
        let cascades = directional && lighting.uses_cascaded_shadows();
        let camera = camera.filter(|_| cascades);
        let local_faces = lighting.local_shadow_face_count() as usize;
        let matrices = [
            directional.then_some(&uniforms.light_matrix),
            cascades.then_some(&uniforms.shadow_cascades.far_matrix),
        ]
        .into_iter()
        .chain(
            (0..MAX_LOCAL_SHADOW_FACES)
                .map(|face| (face < local_faces).then(|| &uniforms.local_shadows.matrices[face])),
        );
        for (index, (tile, matrix)) in self.tiles.iter_mut().zip(matrices).enumerate() {
            let local = index >= 2;
            if local && update == LocalShadowUpdate::Reuse {
                if new_resident {
                    tile.clip = None;
                }
                continue;
            }
            let Some(matrix) = matrix else {
                tile.clip = None;
                tile.receiver = None;
                if local && self.seeding {
                    self.static_tiles[index - 2].clip = None;
                }
                if new_resident {
                    tile.ids.clear();
                    tile.instances.clear();
                    tile.all_resident = false;
                    tile.groups = None;
                }
                continue;
            };
            let receiver = camera.and_then(|view| Receiver::build(uniforms, view, matrix, index));
            if !new_resident
                && !(local && (moving_changed || self.seeding))
                && tile.clip.as_ref() == Some(matrix)
                && tile.receiver == receiver
            {
                continue;
            }
            self.selected.clear();
            let mut all = {
                zeph_profile::scope!("indexed shadow tile select");
                !instances.is_empty()
                    && match LightFrustum::new(*matrix) {
                        Some(mut view) => {
                            if let Some(receiver) = &receiver {
                                view.include_receiver(receiver);
                            }
                            self.tree.select(&view, instances, &mut self.selected)
                        }
                        None => true,
                    }
            };
            let local_partition = partition.filter(|_| local);
            if all && (local_partition.is_some() || !resident.inactive_slots().is_empty()) {
                self.selected.clear();
                self.selected
                    .extend(resident.active_slots().map(|slot| slot as u32));
                all = false;
            } else if !all && !resident.inactive_slots().is_empty() {
                self.selected
                    .retain(|&id| resident.slot_active(id as usize));
            }
            if all {
                self.selected.clear();
            } else if !resident.group_ends().is_empty() {
                self.selected.sort_unstable();
            }
            if let Some(partition) = local_partition {
                if self.seeding {
                    let seed = &mut self.static_tiles[index - 2];
                    seed.revision = seed.revision.wrapping_add(1);
                    seed.clip = Some(*matrix);
                    seed.ids.clear();
                    seed.ids.extend(
                        self.selected
                            .iter()
                            .copied()
                            .filter(|&id| !partition.is_moving(id as usize)),
                    );
                    seed.groups = resident.group_ranges(Some(&seed.ids));
                    seed.instances.clear();
                    seed.instances
                        .extend(seed.ids.iter().map(|&id| instances[id as usize]));
                }
                self.selected.retain(|&id| partition.is_moving(id as usize));
            }
            let selection_changed = all != tile.all_resident || self.selected != tile.ids;
            if new_resident || selection_changed {
                zeph_profile::scope!("indexed shadow tile pack");
                tile.revision = tile.revision.wrapping_add(1);
                if selection_changed || !same_motion_slots || tile.clip.is_none() {
                    tile.all_resident = all;
                    tile.ids.clone_from(&self.selected);
                    tile.groups = resident.group_ranges((!all).then_some(tile.ids.as_slice()));
                }
                tile.instances.clear();
                tile.instances
                    .extend(tile.ids.iter().map(|&id| instances[id as usize]));
            }
            tile.clip = Some(*matrix);
            tile.receiver = receiver;
        }
    }

    pub fn tile(&self, index: usize) -> Option<IndexedShadowCastersTile<'_>> {
        let tile = self.tiles.get(index)?;
        tile.clip?;
        Some(IndexedShadowCastersTile {
            revision: tile.revision,
            instances: if tile.all_resident {
                self.resident.as_ref()?.as_slice()
            } else {
                &tile.instances
            },
            all_resident: tile.all_resident,
            source_slots: (!tile.all_resident).then_some(tile.ids.as_slice()),
            group_ranges: tile.groups.as_ref(),
        })
    }

    pub fn static_local_tile(&self, face: usize) -> Option<IndexedShadowCastersTile<'_>> {
        let tile = self.static_tiles.get(face).filter(|_| self.seeding)?;
        tile.clip?;
        Some(IndexedShadowCastersTile {
            revision: tile.revision,
            instances: &tile.instances,
            all_resident: false,
            source_slots: Some(&tile.ids),
            group_ranges: tile.groups.as_ref(),
        })
    }
}

fn can_refit_grouped_bounds(
    old: &ResidentVisibilityInstances,
    new: &ResidentVisibilityInstances,
) -> bool {
    let groups = old.group_ends();
    // Repartition when a regroup or wider edit could leave poor spatial splits.
    !groups.is_empty()
        && groups == new.group_ends()
        && old
            .as_slice()
            .iter()
            .zip(new.as_slice())
            .filter(|(old, new)| old.center_half_size != new.center_half_size)
            .nth(1)
            .is_none()
}

#[derive(Default)]
struct CasterTree {
    ids: Vec<u32>,
    nodes: Vec<Node>,
}

struct Node {
    bounds: Bounds,
    ids: Range<usize>,
    right: usize,
}

#[derive(Clone, Copy)]
struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}

struct LightFrustum {
    planes: [[f32; 4]; LIGHT_PLANES + MAX_RECEIVER_PLANES],
    roundoff: [f32; 4],
    mask: u32,
}

impl LightFrustum {
    fn new(clip: Matrix) -> Option<Self> {
        let view = VisibilityView::new(clip).ok()?;
        // The shader computes clip coordinates before subtracting planes like w - z.
        let roundoff = clip.map(|column| {
            column
                .iter()
                .map(|value| value.abs() * (16.0 * f32::EPSILON))
                .sum()
        });
        let mut planes = [[0.0; 4]; LIGHT_PLANES + MAX_RECEIVER_PLANES];
        planes[..LIGHT_PLANES].copy_from_slice(&view.planes);
        Some(Self {
            planes,
            roundoff,
            mask: ALL_PLANES,
        })
    }

    fn include_receiver(&mut self, receiver: &Receiver) {
        let planes = receiver.planes();
        let end = LIGHT_PLANES + planes.len();
        self.planes[LIGHT_PLANES..end].copy_from_slice(planes);
        self.mask = (1 << end) - 1;
        for plane in planes {
            for (error, coefficient) in self.roundoff.iter_mut().zip(plane) {
                *error = error.max(coefficient.abs() * (32.0 * f32::EPSILON));
            }
        }
    }
}

impl Bounds {
    fn new() -> Self {
        Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        }
    }

    fn include(&mut self, [x, y, z, half]: [f32; 4]) {
        for (axis, center) in [x, y, z].into_iter().enumerate() {
            self.min[axis] = self.min[axis].min(center - half);
            self.max[axis] = self.max[axis].max(center + half);
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|axis| self.min[axis].min(other.min[axis])),
            max: std::array::from_fn(|axis| self.max[axis].max(other.max[axis])),
        }
    }

    fn clip_planes<const TRACK_INSIDE: bool>(
        self,
        view: &LightFrustum,
        mut planes: u32,
    ) -> Option<u32> {
        let [min_x, min_y, min_z] = self.min;
        let [max_x, max_y, max_z] = self.max;
        let [ex, ey, ez, ew] = view.roundoff;
        let slop = ex * min_x.abs().max(max_x.abs())
            + ey * min_y.abs().max(max_y.abs())
            + ez * min_z.abs().max(max_z.abs())
            + ew
            + f32::EPSILON;
        if !slop.is_finite() {
            return Some(planes);
        }
        let mut crossing = 0;
        while planes != 0 {
            let index = planes.trailing_zeros();
            let bit = 1 << index;
            planes ^= bit;
            let [a, b, c, d] = view.planes[index as usize];
            let u = (a * min_x, a * max_x);
            let v = (b * min_y, b * max_y);
            let w = (c * min_z, c * max_z);
            let upper = u.0.max(u.1) + v.0.max(v.1) + w.0.max(w.1) + d;
            if upper < -slop {
                return None;
            }
            if TRACK_INSIDE {
                let lower = u.0.min(u.1) + v.0.min(v.1) + w.0.min(w.1) + d;
                if !lower.is_finite() || lower < slop {
                    crossing |= bit;
                }
            }
        }
        Some(crossing)
    }
}

impl CasterTree {
    fn rebuild(&mut self, instances: &[VisibilityInstance]) {
        self.ids.clear();
        self.nodes.clear();
        self.ids.extend(0..instances.len() as u32);
        if !self.ids.is_empty() {
            Self::build(&mut self.nodes, &mut self.ids, instances, 0);
        }
    }

    fn refit(&mut self, instances: &[VisibilityInstance]) {
        debug_assert_eq!(self.ids.len(), instances.len());
        // Children follow their parent in the flat tree.
        for index in (0..self.nodes.len()).rev() {
            let node = &self.nodes[index];
            let bounds = if node.right == 0 {
                let mut bounds = Bounds::new();
                for &id in &self.ids[node.ids.clone()] {
                    bounds.include(instances[id as usize].center_half_size);
                }
                bounds
            } else {
                self.nodes[index + 1]
                    .bounds
                    .union(self.nodes[node.right].bounds)
            };
            self.nodes[index].bounds = bounds;
        }
    }

    fn build(
        nodes: &mut Vec<Node>,
        ids: &mut [u32],
        instances: &[VisibilityInstance],
        start: usize,
    ) {
        let mut bounds = Bounds::new();
        for &id in ids.iter() {
            bounds.include(instances[id as usize].center_half_size);
        }
        let index = nodes.len();
        nodes.push(Node {
            bounds,
            ids: start..start + ids.len(),
            right: 0,
        });
        if ids.len() > LEAF_SIZE {
            let [x, y, z] = std::array::from_fn(|axis| bounds.max[axis] - bounds.min[axis]);
            let axis = if x >= y.max(z) {
                0
            } else {
                1 + usize::from(z > y)
            };
            let middle = ids.len() / 2;
            ids.select_nth_unstable_by(middle, |&a, &b| {
                instances[a as usize].center_half_size[axis]
                    .total_cmp(&instances[b as usize].center_half_size[axis])
                    .then(a.cmp(&b))
            });
            let (left, right) = ids.split_at_mut(middle);
            Self::build(nodes, left, instances, start);
            nodes[index].right = nodes.len();
            Self::build(nodes, right, instances, start + middle);
        }
    }

    fn select(
        &self,
        view: &LightFrustum,
        instances: &[VisibilityInstance],
        selected: &mut Vec<u32>,
    ) -> bool {
        let root = &self.nodes[0];
        match root.bounds.clip_planes::<true>(view, view.mask) {
            Some(0) => true,
            None => false,
            Some(planes) => {
                self.select_crossing(0, view, planes, instances, selected);
                selected.len() == instances.len()
            }
        }
    }

    fn select_crossing(
        &self,
        index: usize,
        view: &LightFrustum,
        planes: u32,
        instances: &[VisibilityInstance],
        selected: &mut Vec<u32>,
    ) {
        let node = &self.nodes[index];
        if node.right == 0 {
            selected.extend(self.ids[node.ids.clone()].iter().copied().filter(|&id| {
                let mut bounds = Bounds::new();
                bounds.include(instances[id as usize].center_half_size);
                bounds.clip_planes::<false>(view, planes).is_some()
            }));
        } else {
            // A child is enclosed by the parent's bounds and has no larger roundoff margin.
            for child in [index + 1, node.right] {
                let next = &self.nodes[child];
                match next.bounds.clip_planes::<true>(view, planes) {
                    Some(0) => selected.extend_from_slice(&self.ids[next.ids.clone()]),
                    None => {}
                    Some(crossing) => {
                        self.select_crossing(child, view, crossing, instances, selected)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
