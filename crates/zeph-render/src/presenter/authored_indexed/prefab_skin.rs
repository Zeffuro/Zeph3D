use glam::{Mat4, Vec3};
use zeph_rhi::{ResidentVisibilityInstances, VisibilityBasisUpdate, VisibilityMesh};
use zeph_scene::{EntityId, Runtime, Visual};

use crate::{entity_runtime::PrefabInstances, material_library::SurfaceMaterial};

use super::{
    AuthoredIndexed, Bounds, Context, Geometry, IndexedPick, Result, SkinInput, SurfaceRange,
    indices::PackedIndices,
    skin::{SkinPlacement, VertexUpdates},
};

#[cfg(all(test, feature = "luau"))]
mod tests;

#[derive(Default)]
pub(super) struct SkinnedPrefabs {
    live: Vec<LivePose>,
    placements: Vec<VisibilityBasisUpdate>,
    snapshot: Option<Snapshot>,
}

struct LivePose {
    entity: EntityId,
    binding: u32,
    model: Mat4,
}

struct Snapshot {
    prefix_mesh: VisibilityMesh,
    prefix_instances: ResidentVisibilityInstances,
    mesh: VisibilityMesh,
    instances: ResidentVisibilityInstances,
    materials: Vec<SurfaceMaterial>,
    ranges: Vec<SurfaceRange>,
    skins: Vec<SkinPlacement>,
    picks: Vec<IndexedPick>,
    bounds: Bounds,
}

type DrawData<'a> = (
    &'a VisibilityMesh,
    &'a [SurfaceMaterial],
    &'a [SurfaceRange],
);

impl SkinnedPrefabs {
    pub(super) fn active(&self) -> bool {
        self.snapshot.is_some()
    }

    pub(super) fn bounds(&self) -> Option<Bounds> {
        self.snapshot.as_ref().map(|snapshot| snapshot.bounds)
    }

    fn sample(
        &mut self,
        prefabs: &PrefabInstances,
        runtime: &Runtime,
        prefix: DrawData<'_>,
        prefix_instances: &ResidentVisibilityInstances,
        authored: &[SurfaceMaterial],
        mut input: SkinInput<'_>,
    ) -> Result<bool> {
        self.live.clear();
        self.live
            .extend(prefabs.indexed_members().filter_map(|(entity, visual, _)| {
                let Visual::SkinnedEntity(binding) = visual else {
                    return None;
                };
                let model = runtime.extracted_visual_transform(entity)?;
                Some(LivePose {
                    entity,
                    binding,
                    model,
                })
            }));
        if self.live.is_empty() {
            return Ok(self.snapshot.take().is_some());
        }
        self.live.sort_unstable_by_key(|pose| pose.entity);
        if let Some(snapshot) = &mut self.snapshot
            && self
                .live
                .iter()
                .map(|pose| pose.entity)
                .eq(snapshot.picks.iter().map(|pick| pick.entity))
        {
            return snapshot.update(
                prefix.0,
                prefix_instances,
                &self.live,
                &mut self.placements,
                &mut input,
            );
        }
        self.snapshot = Some(Snapshot::build(
            prefix,
            prefix_instances,
            self.snapshot.as_ref(),
            &self.live,
            &mut self.placements,
            authored,
            &mut input,
        )?);
        Ok(true)
    }
}

impl Snapshot {
    fn build(
        (mesh, materials, ranges): DrawData<'_>,
        prefix_instances: &ResidentVisibilityInstances,
        previous: Option<&Self>,
        live: &[LivePose],
        placements: &mut Vec<VisibilityBasisUpdate>,
        authored: &[SurfaceMaterial],
        input: &mut SkinInput<'_>,
    ) -> Result<Self> {
        let mut builder = Geometry {
            indices: PackedIndices::new(Some(mesh)),
            materials: materials.to_vec(),
            ranges: ranges.to_vec(),
            ..Geometry::default()
        };
        let vertex_count = mesh
            .material_vertex_count()
            .context("missing indexed skin prefix")?;
        let retained = previous
            .filter(|previous| mesh.same_allocation(&previous.prefix_mesh))
            .map_or(mesh, |previous| &previous.mesh);
        builder
            .vertices
            .append_from_mesh(retained, 0..vertex_count)?;
        builder.indices.append_reused(
            mesh.wide_indices()
                .context("missing indexed skin prefix indices")?,
            0,
            0,
        )?;
        let mut start = 0;
        for &end in mesh.draw_group_ends() {
            let end = end as usize;
            builder.draw_groups.push(
                ranges[start..end]
                    .iter()
                    .map(|range| range.end - range.start)
                    .collect(),
            );
            start = end;
        }

        let mut skins = Vec::with_capacity(live.len());
        let mut picks = Vec::with_capacity(live.len());
        let mut bounds = Bounds::empty();
        placements.clear();
        for (index, pose) in live.iter().enumerate() {
            let (_, skin) = builder.append_skin(
                authored,
                input,
                pose.binding,
                Some(pose.entity),
                pose.model,
            )?;
            let slot = prefix_instances.len() + index;
            let placement = skin.pose.bounds(pose.model);
            add_bounds(&mut bounds, placement)?;
            placements.push(VisibilityBasisUpdate {
                slot,
                bounds: placement,
                basis: None,
            });
            picks.push(IndexedPick {
                entity: pose.entity,
                cube: false,
                slot,
                indices: skin.indices.clone(),
                geometry_center: Vec3::ZERO,
                sway_extent: Vec3::ZERO,
                skin: None,
                rigid_body: None,
            });
            skins.push(skin);
        }
        Ok(Self {
            prefix_mesh: mesh.clone(),
            prefix_instances: prefix_instances.clone(),
            mesh: builder
                .indices
                .into_mesh(builder.vertices, builder.draw_groups)?,
            instances: prefix_instances.with_appended_runtime_groups(placements, None)?,
            materials: builder.materials,
            ranges: builder.ranges,
            skins,
            picks,
            bounds,
        })
    }

    fn update(
        &mut self,
        mesh: &VisibilityMesh,
        prefix_instances: &ResidentVisibilityInstances,
        live: &[LivePose],
        placements: &mut Vec<VisibilityBasisUpdate>,
        input: &mut SkinInput<'_>,
    ) -> Result<bool> {
        let mut updates = VertexUpdates::with_pose_reuse(self.skins.len() > 1);
        if !mesh.same_allocation(&self.prefix_mesh) {
            updates.replace_prefix(&self.mesh, &self.prefix_mesh, mesh)?;
        }
        let mut bounds = Bounds::empty();
        let mut posed = Vec::new();
        placements.clear();
        let same_prefix = prefix_instances.same_snapshot(&self.prefix_instances);
        for (index, (pose, skin)) in live.iter().zip(&self.skins).enumerate() {
            let bounds_at_pose =
                match updates.stage(&self.mesh, &self.materials, skin, input, pose.model)? {
                    Some(next) => {
                        let bounds = next.bounds(pose.model);
                        posed.push((index, next));
                        bounds
                    }
                    None => skin.pose.bounds(pose.model),
                };
            add_bounds(&mut bounds, bounds_at_pose)?;
            let slot = prefix_instances.len() + index;
            if !same_prefix || bounds_at_pose != self.instances.instance(slot).center_half_size {
                placements.push(VisibilityBasisUpdate {
                    slot,
                    bounds: bounds_at_pose,
                    basis: None,
                });
            }
        }
        let current_mesh = updates.finish(&self.mesh)?;
        let instances = if same_prefix {
            self.instances.with_rest_basis_updates(placements)?
        } else {
            let same_order = prefix_instances.shares_authored_slot_order(&self.prefix_instances);
            prefix_instances
                .with_appended_runtime_groups(placements, same_order.then_some(&self.instances))?
        };
        for (index, pose) in posed {
            self.skins[index].pose = pose;
        }
        if !same_prefix {
            for (index, pick) in self.picks.iter_mut().enumerate() {
                pick.slot = prefix_instances.len() + index;
            }
        }
        self.prefix_mesh = mesh.clone();
        self.prefix_instances = prefix_instances.clone();
        self.mesh = current_mesh;
        self.instances = instances;
        let moved = bounds.min != self.bounds.min || bounds.max != self.bounds.max;
        self.bounds = bounds;
        Ok(moved)
    }
}

fn add_bounds(bounds: &mut Bounds, [x, y, z, half]: [f32; 4]) -> Result<()> {
    bounds.include_instance(Vec3::new(x, y, z), Vec3::splat(half))
}

impl AuthoredIndexed {
    pub(in crate::presenter) fn has_skinned_prefabs(&self) -> bool {
        self.skinned_prefabs.is_some()
    }

    pub(in crate::presenter) fn sample_skinned_prefabs(
        &mut self,
        prefabs: &PrefabInstances,
        runtime: &Runtime,
        authored: &[SurfaceMaterial],
        input: SkinInput<'_>,
    ) -> Result<bool> {
        let Some(mut skins) = self.skinned_prefabs.take() else {
            return Ok(false);
        };
        let result = skins.sample(
            prefabs,
            runtime,
            (&self.mesh, &self.materials, &self.ranges),
            self.rigid_prefab_instances(),
            authored,
            input,
        );
        self.skinned_prefabs = Some(skins);
        result
    }

    pub(in crate::presenter) fn draw_data(&self) -> DrawData<'_> {
        self.skinned_prefabs
            .as_ref()
            .and_then(|skins| skins.snapshot.as_ref())
            .map_or(
                (
                    &self.mesh,
                    self.materials.as_slice(),
                    self.ranges.as_slice(),
                ),
                |snapshot| {
                    (
                        &snapshot.mesh,
                        snapshot.materials.as_slice(),
                        snapshot.ranges.as_slice(),
                    )
                },
            )
    }

    pub(in crate::presenter) fn resident_instances(&self) -> &ResidentVisibilityInstances {
        self.skinned_prefabs
            .as_ref()
            .and_then(|skins| skins.snapshot.as_ref())
            .map_or_else(
                || self.rigid_prefab_instances(),
                |snapshot| &snapshot.instances,
            )
    }

    pub(super) fn skinned_prefab_picks(&self) -> &[IndexedPick] {
        self.skinned_prefabs
            .as_ref()
            .and_then(|skins| skins.snapshot.as_ref())
            .map_or(&[], |snapshot| snapshot.picks.as_slice())
    }

    pub(super) fn skinned_prefab_placements(
        &self,
    ) -> impl Iterator<Item = (&IndexedPick, &SkinPlacement)> {
        self.skinned_prefabs
            .as_ref()
            .and_then(|skins| skins.snapshot.as_ref())
            .into_iter()
            .flat_map(|snapshot| snapshot.picks.iter().zip(&snapshot.skins))
    }
}
