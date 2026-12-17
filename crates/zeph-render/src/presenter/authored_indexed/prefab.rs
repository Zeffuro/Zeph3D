use std::{collections::HashMap, ops::Range, sync::Arc};

use anyhow::{Context, Result, ensure};
use glam::{Mat3, Vec3};
use zeph_rhi::{MAX_AUTHORED_GROUPS, ResidentVisibilityInstances, VisibilityBasisUpdate};
use zeph_scene::{EntityId, Runtime, Visual};

use crate::{Project, entity_runtime::PrefabInstances, material_library::SurfaceMaterial};

use super::{AuthoredIndexed, Bounds, Geometry, Group, IndexedPick, Shape, basis_key, shared};

#[cfg(all(test, feature = "luau"))]
mod tests;

type Key = (Shape, [u32; 9]);

struct MemberGeometry {
    linear: Mat3,
    center: Vec3,
    half: f32,
    indices: Range<usize>,
}

impl MemberGeometry {
    fn placement(&self) -> shared::Placement {
        shared::Placement {
            slot: 0,
            linear: self.linear,
            center: self.center,
            half: self.half,
            sway: Vec3::ZERO,
        }
    }
}

pub(super) struct GeometrySet {
    by_shape: HashMap<Key, usize>,
    groups: Vec<MemberGeometry>,
}

impl GeometrySet {
    fn group(&self, visual: zeph_scene::Visual, linear: Mat3) -> Result<usize> {
        let key = (Shape::try_from(visual)?, basis_key(linear));
        self.by_shape
            .get(&key)
            .copied()
            .context("missing indexed prefab geometry")
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) fn check_transform(
        &self,
        &(visual, linear): &(zeph_scene::Visual, Mat3),
        model: glam::Mat4,
    ) -> Result<()> {
        let group = self.group(visual, linear)?;
        self.groups[group].placement().pose(model)?;
        Ok(())
    }
}

pub(super) struct Placements {
    pub(super) geometry: Arc<GeometrySet>,
    members: Vec<(usize, EntityId, VisibilityBasisUpdate)>,
    group_sizes: Vec<usize>,
    poses: Vec<VisibilityBasisUpdate>,
    snapshot: Option<Snapshot>,
}

struct Snapshot {
    authored: ResidentVisibilityInstances,
    current: ResidentVisibilityInstances,
    picks: Vec<IndexedPick>,
    group_sizes: Vec<usize>,
    bounds: Bounds,
}

impl Placements {
    pub(super) fn pack(
        prefabs: Option<&PrefabInstances>,
        project: &Project,
        materials: &[SurfaceMaterial],
        builder: &mut Geometry<'_>,
        groups: &mut Vec<Group>,
        source_mesh_coordinates: bool,
    ) -> Result<Option<Box<Self>>> {
        let Some(prefabs) = prefabs else {
            return Ok(None);
        };
        let mut by_shape = HashMap::new();
        let mut geometry = Vec::new();
        for (visual, rest) in prefabs.indexed_visuals() {
            if matches!(visual, Visual::SkinnedEntity(_)) {
                continue;
            }
            let shape = Shape::try_from(visual)?;
            let linear = Mat3::from_mat4(rest);
            let key = (shape, basis_key(linear));
            if let std::collections::hash_map::Entry::Vacant(entry) = by_shape.entry(key) {
                ensure!(
                    groups.len() < MAX_AUTHORED_GROUPS,
                    "too many authored indexed groups"
                );
                let group = builder.append_group(
                    project,
                    materials,
                    shape,
                    linear,
                    source_mesh_coordinates,
                )?;
                entry.insert(geometry.len());
                geometry.push(MemberGeometry {
                    linear,
                    center: group.center,
                    half: group.half_size,
                    indices: group.indices.clone(),
                });
                groups.push(group);
            }
        }
        Ok((!geometry.is_empty()).then(|| {
            Box::new(Self {
                group_sizes: vec![0; geometry.len()],
                geometry: Arc::new(GeometrySet {
                    by_shape,
                    groups: geometry,
                }),
                members: Vec::new(),
                poses: Vec::new(),
                snapshot: None,
            })
        }))
    }

    fn sample(
        &mut self,
        prefabs: &PrefabInstances,
        runtime: &Runtime,
        authored: &ResidentVisibilityInstances,
    ) -> Result<bool> {
        self.members.clear();
        for (entity, visual, rest) in prefabs.indexed_members() {
            if matches!(visual, Visual::SkinnedEntity(_)) {
                continue;
            }
            let Some(model) = runtime.extracted_visual_transform(entity) else {
                continue;
            };
            let group = self.geometry.group(visual, Mat3::from_mat4(rest))?;
            let placement = self.geometry.groups[group].placement();
            let pose = placement.pose(model).or_else(|error| {
                runtime
                    .fixed_visual_transform(entity)
                    .filter(|fixed| *fixed != model)
                    .map_or_else(|| Err(error), |fixed| placement.pose(fixed))
            })?;
            self.members.push((group, entity, pose));
        }
        if self.members.is_empty() {
            return Ok(self.snapshot.take().is_some());
        }
        self.members
            .sort_unstable_by_key(|&(group, entity, _)| (group, entity));
        self.group_sizes.fill(0);
        let mut bounds = Bounds::empty();
        for (offset, (group, _, pose)) in self.members.iter_mut().enumerate() {
            self.group_sizes[*group] += 1;
            pose.slot = authored.len() + offset;
            let [x, y, z, half] = pose.bounds;
            bounds.include_instance(Vec3::new(x, y, z), Vec3::splat(half))?;
        }

        self.poses.clear();
        let same_members = self.snapshot.as_ref().is_some_and(|previous| {
            self.group_sizes == previous.group_sizes
                && self
                    .members
                    .iter()
                    .map(|&(_, entity, _)| entity)
                    .eq(previous.picks.iter().map(|pick| pick.entity))
                && authored.shares_authored_slot_order(&previous.authored)
        });
        if let Some(previous) = self.snapshot.as_mut().filter(|_| same_members)
            && authored.same_snapshot(&previous.authored)
        {
            self.poses
                .extend(self.members.iter().filter_map(|&(_, _, pose)| {
                    (pose.bounds != previous.current.instance(pose.slot).center_half_size
                        || pose.basis.as_ref() != previous.current.basis(pose.slot))
                    .then_some(pose)
                }));
            if !self.poses.is_empty() {
                previous.current = previous.current.with_rest_basis_updates(&self.poses)?;
            }
            let moved = bounds.min != previous.bounds.min || bounds.max != previous.bounds.max;
            previous.bounds = bounds;
            return Ok(moved);
        }
        self.poses
            .extend(self.members.iter().map(|&(_, _, pose)| pose));
        let current = authored.with_runtime_group_members(
            &self.group_sizes,
            &self.poses,
            self.snapshot
                .as_ref()
                .filter(|_| same_members)
                .map(|previous| (&previous.authored, &previous.current)),
        )?;
        let picks = self
            .members
            .iter()
            .map(|&(group, entity, pose)| {
                let geometry = &self.geometry.groups[group];
                IndexedPick {
                    entity,
                    cube: false,
                    slot: pose.slot,
                    indices: geometry.indices.clone(),
                    geometry_center: geometry.center,
                    sway_extent: Vec3::ZERO,
                    skin: None,
                    rigid_body: None,
                }
            })
            .collect();
        self.snapshot = Some(Snapshot {
            authored: authored.clone(),
            current,
            picks,
            group_sizes: self.group_sizes.clone(),
            bounds,
        });
        Ok(true)
    }

    pub(super) fn bounds(&self) -> Option<Bounds> {
        self.snapshot.as_ref().map(|snapshot| snapshot.bounds)
    }
}

impl AuthoredIndexed {
    pub(in crate::presenter) fn sample_indexed_prefabs(
        &mut self,
        prefabs: &PrefabInstances,
        runtime: &Runtime,
    ) -> Result<bool> {
        self.prefabs.as_mut().map_or(Ok(false), |placements| {
            placements.sample(prefabs, runtime, &self.instances)
        })
    }

    pub(super) fn rigid_prefab_instances(&self) -> &ResidentVisibilityInstances {
        self.prefabs
            .as_ref()
            .and_then(|placements| placements.snapshot.as_ref())
            .map_or(&self.instances, |snapshot| &snapshot.current)
    }

    pub(super) fn prefab_picks(&self) -> &[IndexedPick] {
        self.prefabs
            .as_ref()
            .and_then(|placements| placements.snapshot.as_ref())
            .map_or(&[], |snapshot| snapshot.picks.as_slice())
    }
}
