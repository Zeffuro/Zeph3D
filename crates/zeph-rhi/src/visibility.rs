use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable};

use crate::{Draw, Frame, MAX_VERTICES, Vertex};

mod authored_vertices;
mod basis;
mod blend;
mod groups;
mod lod;
mod motion_partition;
mod poses;
mod runtime_groups;
mod shadow_casters;
mod translation;
pub use authored_vertices::{AuthoredVertexCopy, AuthoredVertexStream};
use authored_vertices::{AuthoredVertices, RetainedVertices};
pub use basis::{VisibilityBasis, VisibilityBasisUpdate};
pub use blend::*;
use groups::MeshGroups;
pub use groups::{
    MAX_AUTHORED_DRAW_COUNT, MAX_AUTHORED_GROUPS, MAX_AUTHORED_INDEX_COUNT,
    MAX_AUTHORED_VERTEX_BYTES, MAX_VISIBILITY_MESH_GROUPS, VisibilityGroupRanges,
};
use lod::MeshLodLayout;
pub use lod::{VisibilityLod, VisibilityLodBins, VisibilityLodRanges, VisibilityLodView};
pub use motion_partition::VisibilityMotionPartition;
use poses::InstanceValues;
pub use shadow_casters::*;
pub use translation::VisibilityTranslationSource;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct VisibilityInstance {
    pub center_half_size: [f32; 4],
    pub color: [f32; 4],
}

pub const MAX_RESIDENT_VISIBILITY_INSTANCES: usize = 65_536;

#[derive(Clone, Debug)]
pub struct ResidentVisibilityInstances {
    values: Arc<InstanceValues>,
    bases: Option<Arc<[(usize, VisibilityBasis)]>>,
    has_nonopaque: bool,
    motion_slots: Option<Arc<()>>,
    motion_partition: Option<Arc<VisibilityMotionPartition>>,
    inactive_slots: Option<Arc<[usize]>>,
    group_ends: Option<Arc<Vec<u32>>>,
    camera_distances: Option<Arc<[Option<CameraDistance>]>>,
    camera_distance_filter: bool,
}

#[derive(Clone, Copy, Debug)]
struct CameraDistance {
    rest_center: [f32; 3],
    squared: f32,
}

impl ResidentVisibilityInstances {
    pub fn new(instances: Vec<VisibilityInstance>) -> Result<Self> {
        ensure!(
            instances.len() <= MAX_RESIDENT_VISIBILITY_INSTANCES,
            "resident visibility instances exceed the limit of {MAX_RESIDENT_VISIBILITY_INSTANCES}"
        );
        validate_instances(&instances)?;
        let has_nonopaque = instances.iter().any(|instance| instance.color[3] < 1.0);
        Ok(Self {
            values: Arc::new(InstanceValues::Dense(instances.into_boxed_slice())),
            bases: None,
            has_nonopaque,
            motion_slots: None,
            motion_partition: None,
            inactive_slots: None,
            group_ends: None,
            camera_distances: None,
            camera_distance_filter: false,
        })
    }

    pub fn new_moving(instances: Vec<VisibilityInstance>) -> Result<Self> {
        let mut batch = Self::new(instances)?;
        batch.motion_slots = Some(Arc::new(()));
        Ok(batch)
    }

    /// Keep each instance in its original slot when changing its center or size.
    pub fn with_moved_instances(&self, instances: Vec<VisibilityInstance>) -> Result<Self> {
        ensure!(
            self.motion_slots.is_some() && self.values.len() == instances.len(),
            "moving visibility snapshots require the original instance slots"
        );
        ensure!(
            self.as_slice()
                .iter()
                .zip(&instances)
                .all(|(old, new)| old.color == new.color),
            "moving visibility snapshots must preserve slot colors"
        );
        ensure!(
            self.motion_partition().is_none_or(
                |partition| partition.preserves_static_poses(self.as_slice(), &instances)
            ),
            "moving visibility snapshots must preserve static poses"
        );
        validate_instances(&instances)?;
        for &(slot, _) in self.bases() {
            self.validate_basis_bounds(slot, instances[slot].center_half_size)?;
        }
        Ok(Self {
            values: Arc::new(InstanceValues::Dense(instances.into_boxed_slice())),
            bases: self.bases.clone(),
            has_nonopaque: self.has_nonopaque,
            motion_slots: self.motion_slots.clone(),
            motion_partition: self.motion_partition.clone(),
            inactive_slots: self.inactive_slots.clone(),
            group_ends: self.group_ends.clone(),
            camera_distances: self.camera_distances.clone(),
            camera_distance_filter: self.camera_distance_filter,
        })
    }

    /// Update the authored rest poses, including camera-distance anchors.
    pub fn with_moved_rest_instances(&self, instances: Vec<VisibilityInstance>) -> Result<Self> {
        let mut resident = self.with_moved_instances(instances)?;
        if let Some(limits) = &self.camera_distances {
            let center = |instance: &VisibilityInstance| {
                let [x, y, z, _] = instance.center_half_size;
                [x, y, z]
            };
            if limits
                .iter()
                .zip(resident.as_slice())
                .any(|(limit, pose)| limit.is_some_and(|limit| limit.rest_center != center(pose)))
            {
                resident.camera_distances = Some(
                    limits
                        .iter()
                        .zip(resident.as_slice())
                        .map(|(limit, pose)| {
                            limit.map(|limit| CameraDistance {
                                rest_center: center(pose),
                                ..limit
                            })
                        })
                        .collect(),
                );
            }
        }
        Ok(resident)
    }

    pub fn has_motion_slots(&self) -> bool {
        self.motion_slots.is_some()
    }

    pub fn same_motion_slots(&self, other: &Self) -> bool {
        self.same_motion_layout(other) && self.same_camera_distances(other)
    }

    /// Compare the identity of moving slots independently of camera distance anchors.
    pub fn same_motion_layout(&self, other: &Self) -> bool {
        self.motion_slots
            .as_ref()
            .zip(other.motion_slots.as_ref())
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }

    pub fn as_slice(&self) -> &[VisibilityInstance] {
        self.values.as_slice()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn translation(&self) -> Option<(&VisibilityTranslationSource, [f32; 3])> {
        match self.values.as_ref() {
            InstanceValues::Dense(_) | InstanceValues::Sparse(_) => None,
            InstanceValues::Translated(recipe) => Some((&recipe.source, recipe.displacement)),
        }
    }

    pub fn same_allocation(&self, other: &Self) -> bool {
        self.same_packed_poses(other)
            && self.same_bases(other)
            && self.same_camera_distances(other)
            && self.same_active_slots(other)
    }

    pub fn same_packed_poses(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.values, &other.values)
    }

    fn same_camera_distances(&self, other: &Self) -> bool {
        match (
            self.active_camera_distances(),
            other.active_camera_distances(),
        ) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn with_camera_distances(mut self, distances: Vec<Option<f32>>) -> Result<Self> {
        ensure!(
            distances.len() == self.len()
                && distances
                    .iter()
                    .flatten()
                    .all(|distance| { *distance > 0.0 && (distance * distance).is_finite() }),
            "camera distances require one positive finite limit or no limit per slot"
        );
        self.camera_distances = distances.iter().any(Option::is_some).then(|| {
            distances
                .into_iter()
                .zip(self.as_slice())
                .map(|(distance, instance)| {
                    let [x, y, z, _] = instance.center_half_size;
                    distance.map(|distance| CameraDistance {
                        rest_center: [x, y, z],
                        squared: distance * distance,
                    })
                })
                .collect()
        });
        self.camera_distance_filter = self.camera_distances.is_some();
        Ok(self)
    }

    pub fn supports_camera_distance_filter(&self) -> bool {
        self.camera_distances.is_some()
    }

    pub fn set_camera_distance_filter(&mut self, enabled: bool) -> bool {
        let enabled = enabled && self.supports_camera_distance_filter();
        std::mem::replace(&mut self.camera_distance_filter, enabled) != enabled
    }

    pub fn has_camera_distances(&self) -> bool {
        self.camera_distance_filter
    }

    fn active_camera_distances(&self) -> Option<&Arc<[Option<CameraDistance>]>> {
        self.camera_distances
            .as_ref()
            .filter(|_| self.camera_distance_filter)
    }

    pub fn camera_distance_visible(&self, slot: usize, eye: &[f32; 4]) -> bool {
        // An orthographic eye stores a direction instead of a world position.
        eye[3] == 0.0
            || self
                .active_camera_distances()
                .and_then(|limits| limits[slot])
                .is_none_or(|limit| {
                    let [x, y, z] = limit.rest_center;
                    let [dx, dy, dz] = [x - eye[0], y - eye[1], z - eye[2]];
                    dx * dx + dy * dy + dz * dz <= limit.squared
                })
    }
}

#[derive(Clone, Debug)]
pub struct VisibilityMesh(Arc<MeshData>);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct VisibilityMaterialVertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
    pub uv: [f32; 2],
    pub normal_roughness: [f32; 4],
    pub tangent: [f32; 4],
    pub emissive_occlusion: [f32; 4],
    /// Metallic factor, normal scale, alpha cutoff and cooked sidedness.
    pub surface: [f32; 4],
    pub metal_normal_uv: [f32; 4],
    pub occlusion_emissive_uv: [f32; 4],
}

#[derive(Clone, Debug)]
enum MeshVertices {
    Shaded(Vec<[f32; 4]>),
    Material(Vec<VisibilityMaterialVertex>),
    Authored(AuthoredVertices),
}

#[derive(Clone, Debug)]
struct MeshData {
    vertices: MeshVertices,
    indices: Vec<u16>,
    authored_indices: Option<Arc<Vec<u32>>>,
    retained_vertices: Option<RetainedVertices>,
    lods: MeshLodLayout,
    groups: Option<Arc<MeshGroups>>,
}

impl VisibilityMesh {
    pub fn new(vertices: Vec<[f32; 4]>, indices: Vec<u16>) -> Result<Self> {
        Self::validate_indices(vertices.len(), &indices)?;
        ensure!(
            vertices.iter().all(|&[x, y, z, shade]| {
                Self::inside_bounds([x, y, z]) && (0.0..=1.0).contains(&shade)
            }),
            "visibility mesh positions must fit the unit bounds and shades must be normalized"
        );
        Ok(Self(Arc::new(MeshData {
            vertices: MeshVertices::Shaded(vertices),
            indices,
            authored_indices: None,
            retained_vertices: None,
            lods: MeshLodLayout::default(),
            groups: None,
        })))
    }

    pub fn new_textured(
        vertices: Vec<VisibilityMaterialVertex>,
        indices: Vec<u16>,
    ) -> Result<Self> {
        Self::validate_indices(vertices.len(), &indices)?;
        Self::validate_material_vertices(&vertices)?;
        Ok(Self(Arc::new(MeshData {
            vertices: MeshVertices::Material(vertices),
            indices,
            authored_indices: None,
            retained_vertices: None,
            lods: MeshLodLayout::default(),
            groups: None,
        })))
    }

    fn validate_material_vertices(vertices: &[VisibilityMaterialVertex]) -> Result<()> {
        ensure!(
            vertices.iter().all(|vertex| {
                let [metallic, _, cutoff, side] = vertex.surface;
                Self::inside_bounds(vertex.position)
                    && bytemuck::cast_slice::<_, f32>(std::slice::from_ref(vertex))
                        .iter()
                        .all(|value| value.is_finite())
                    && vertex.color.iter().all(|value| (0.0..=1.0).contains(value))
                    && (1.0..=2.0).contains(&vertex.normal_roughness[3])
                    && (0.0..=1.0).contains(&metallic)
                    && cutoff >= 0.0
                    && matches!(side, 0.0 | 1.0 | 2.0)
            }),
            "invalid indexed material vertex"
        );
        Ok(())
    }

    fn inside_bounds(position: [f32; 3]) -> bool {
        position.iter().all(|axis| (-1.0..=1.0).contains(axis))
    }

    fn validate_indices(vertices: usize, indices: &[u16]) -> Result<()> {
        ensure!(
            vertices <= usize::from(u16::MAX) + 1
                && !indices.is_empty()
                && indices.len().is_multiple_of(3)
                && indices.len() <= MAX_VERTICES,
            "visibility mesh requires at most {MAX_VERTICES} triangle indices"
        );
        ensure!(
            indices.iter().all(|&index| usize::from(index) < vertices),
            "visibility mesh index is outside the vertex stream"
        );
        Ok(())
    }

    pub fn vertices(&self) -> &[[f32; 4]] {
        match &self.0.vertices {
            MeshVertices::Shaded(vertices) => vertices,
            MeshVertices::Material(_) | MeshVertices::Authored(_) => &[],
        }
    }

    pub fn material_vertices(&self) -> Option<&[VisibilityMaterialVertex]> {
        match &self.0.vertices {
            MeshVertices::Material(vertices) => Some(vertices),
            MeshVertices::Authored(vertices) => Some(vertices.as_slice()),
            MeshVertices::Shaded(_) => None,
        }
    }

    pub fn material_vertex_count(&self) -> Option<usize> {
        match &self.0.vertices {
            MeshVertices::Material(vertices) => Some(vertices.len()),
            MeshVertices::Authored(vertices) => Some(vertices.len()),
            MeshVertices::Shaded(_) => None,
        }
    }

    fn material_vertex_chunk(&self, index: usize) -> Option<(usize, &[VisibilityMaterialVertex])> {
        match &self.0.vertices {
            MeshVertices::Material(vertices) => (index < vertices.len()).then_some((0, vertices)),
            MeshVertices::Authored(vertices) => vertices.chunk(index),
            MeshVertices::Shaded(_) => None,
        }
    }

    pub fn material_vertex_reader<'a>(
        &'a self,
    ) -> Option<impl FnMut(usize) -> &'a VisibilityMaterialVertex> {
        self.material_vertex_count()?;
        let (mut start, mut chunk) = (0, &[][..]);
        Some(move |index| {
            if index < start || index - start >= chunk.len() {
                (start, chunk) = self
                    .material_vertex_chunk(index)
                    .expect("validated mesh vertex index");
            }
            &chunk[index - start]
        })
    }

    pub fn visit_material_vertex_chunks<'a>(
        &'a self,
        range: std::ops::Range<usize>,
        mut visit: impl FnMut(usize, &'a [VisibilityMaterialVertex]),
    ) -> Option<()> {
        match &self.0.vertices {
            MeshVertices::Material(vertices) => {
                let start = range.start;
                let slice = vertices.get(range)?;
                if !slice.is_empty() {
                    visit(start, slice);
                }
            }
            MeshVertices::Authored(vertices) => vertices.visit(range, visit)?,
            MeshVertices::Shaded(_) => return None,
        }
        Some(())
    }

    pub fn indices(&self) -> &[u16] {
        if self.0.authored_indices.is_some() {
            return &[];
        }
        let end = self
            .0
            .groups
            .as_ref()
            .map(|groups| groups.base_index_count)
            .or_else(|| self.0.lods.base_count())
            .unwrap_or(self.0.indices.len());
        &self.0.indices[..end]
    }

    pub fn all_indices(&self) -> &[u16] {
        &self.0.indices
    }

    pub fn wide_indices(&self) -> Option<&[u32]> {
        self.0.authored_indices.as_deref().map(Vec::as_slice)
    }

    pub fn index_count(&self) -> usize {
        self.wide_indices()
            .map_or_else(|| self.indices().len(), <[u32]>::len)
    }

    pub fn index_bytes(&self) -> &[u8] {
        if let Some(indices) = self.wide_indices() {
            bytemuck::cast_slice(indices)
        } else {
            bytemuck::cast_slice(self.all_indices())
        }
    }

    pub fn same_allocation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct VisibilityView {
    clip: [[f32; 4]; 4],
    planes: [[f32; 4]; 6],
    eye: [f32; 4],
}

impl VisibilityView {
    pub fn new(clip_from_world: [[f32; 4]; 4]) -> Result<Self> {
        Self::with_eye(clip_from_world, [0.0, 0.0, 1.0, 0.0])
    }

    pub fn with_eye(clip_from_world: [[f32; 4]; 4], eye: [f32; 4]) -> Result<Self> {
        let [x, y, z, w] = std::array::from_fn(|row| clip_from_world.map(|column| column[row]));
        let side = |row: [f32; 4], sign| std::array::from_fn(|i| w[i] + row[i] * sign);
        // The clip depth interval is [0, w] in both reverse-Z and forward-Z.
        let planes = [
            side(x, 1.),
            side(x, -1.),
            side(y, 1.),
            side(y, -1.),
            z,
            side(z, -1.),
        ];
        let view = Self {
            clip: clip_from_world,
            planes,
            eye,
        };
        view.validate()?;
        Ok(view)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.clip
                .iter()
                .chain(&self.planes)
                .flatten()
                .chain(&self.eye)
                .all(|value| value.is_finite())
                && matches!(self.eye[3], 0.0 | 1.0),
            "nonfinite visibility transform"
        );
        Ok(())
    }

    pub fn clip_from_world(&self) -> &[[f32; 4]; 4] {
        &self.clip
    }

    pub fn eye(&self) -> &[f32; 4] {
        &self.eye
    }

    pub fn contains(&self, instance: &VisibilityInstance) -> bool {
        let [x, y, z, half_size] = instance.center_half_size;
        self.planes.iter().all(|&[a, b, c, d]| {
            let distance = a * x + b * y + c * z + d;
            let reach = half_size * (a.abs() + b.abs() + c.abs());
            distance + reach >= 0.0
        })
    }

    pub fn select(&self, instances: &[VisibilityInstance], visible: &mut Vec<u32>) {
        visible.clear();
        visible.extend(
            instances
                .iter()
                .enumerate()
                .filter_map(|(id, instance)| self.contains(instance).then_some(id as u32)),
        );
    }

    fn transform(&self, [x, y, z]: [f32; 3]) -> [f32; 4] {
        let [a, b, c, d] = self.clip;
        std::array::from_fn(|i| a[i] * x + b[i] * y + c[i] * z + d[i])
    }
}

#[derive(Clone, Copy)]
pub struct VisibilityFrame<'a> {
    pub view: VisibilityView,
    geometry: VisibilityGeometry<'a>,
    transparency: IndexedTransparency,
    lod_view: Option<VisibilityLodView>,
    stream_draws: &'a [Draw],
    deforming_geometry: bool,
    script_bases: bool,
}

#[derive(Clone, Copy)]
enum VisibilityGeometry<'a> {
    Cubes(&'a [VisibilityInstance]),
    Mesh(&'a VisibilityMesh, &'a ResidentVisibilityInstances),
}

impl<'a> VisibilityFrame<'a> {
    pub fn new(view: VisibilityView, instances: &'a [VisibilityInstance]) -> Self {
        Self {
            view,
            geometry: VisibilityGeometry::Cubes(instances),
            transparency: IndexedTransparency::Sorted,
            lod_view: None,
            stream_draws: &[],
            deforming_geometry: false,
            script_bases: false,
        }
    }

    pub fn with_mesh(
        view: VisibilityView,
        mesh: &'a VisibilityMesh,
        instances: &'a ResidentVisibilityInstances,
    ) -> Self {
        Self {
            view,
            geometry: VisibilityGeometry::Mesh(mesh, instances),
            transparency: IndexedTransparency::Sorted,
            lod_view: None,
            stream_draws: &[],
            deforming_geometry: false,
            script_bases: false,
        }
    }

    /// Bind screen-space draws to the separate HDR frame vertex stream.
    pub fn with_overlay_draws(self, draws: &'a [Draw]) -> Self {
        self.with_stream_draws(draws)
    }

    /// Bind streamed draws to `Frame::vertices` alongside the indexed mesh.
    pub fn with_stream_draws(mut self, draws: &'a [Draw]) -> Self {
        self.stream_draws = draws;
        self
    }

    pub fn with_deforming_geometry(mut self, deforming: bool) -> Self {
        self.deforming_geometry = deforming;
        self
    }

    pub fn has_deforming_geometry(&self) -> bool {
        self.deforming_geometry
    }

    pub fn with_script_bases(mut self, enabled: bool) -> Self {
        self.script_bases = enabled;
        self
    }

    pub fn may_use_script_bases(&self) -> bool {
        self.script_bases
    }

    pub(crate) fn stream_draws(self) -> &'a [Draw] {
        self.stream_draws
    }

    pub fn with_transparency(mut self, transparency: IndexedTransparency) -> Self {
        self.transparency = transparency;
        self
    }

    pub fn transparency(&self) -> IndexedTransparency {
        self.transparency
    }

    pub fn instances(&self) -> &'a [VisibilityInstance] {
        match self.geometry {
            VisibilityGeometry::Cubes(instances) => instances,
            VisibilityGeometry::Mesh(_, instances) => instances.as_slice(),
        }
    }

    /// Read a packed slot without requesting a contiguous pose buffer.
    pub fn instance(&self, slot: usize) -> &'a VisibilityInstance {
        match self.geometry {
            VisibilityGeometry::Cubes(instances) => &instances[slot],
            VisibilityGeometry::Mesh(_, instances) => instances.instance(slot),
        }
    }

    pub fn instance_count(&self) -> usize {
        match self.geometry {
            VisibilityGeometry::Cubes(instances) => instances.len(),
            VisibilityGeometry::Mesh(_, instances) => instances.len(),
        }
    }

    pub fn mesh(&self) -> Option<&'a VisibilityMesh> {
        match self.geometry {
            VisibilityGeometry::Cubes(_) => None,
            VisibilityGeometry::Mesh(mesh, _) => Some(mesh),
        }
    }

    pub fn resident_instances(&self) -> Option<&'a ResidentVisibilityInstances> {
        match self.geometry {
            VisibilityGeometry::Cubes(_) => None,
            VisibilityGeometry::Mesh(_, instances) => Some(instances),
        }
    }

    pub fn camera_contains(&self, slot: usize) -> bool {
        self.resident_instances().is_none_or(|resident| {
            resident.slot_active(slot) && resident.camera_distance_visible(slot, self.view.eye())
        }) && self.view.contains(self.instance(slot))
    }

    pub fn select_camera(&self, visible: &mut Vec<u32>) {
        if let Some(resident) = self.resident_instances()
            && matches!(resident.values.as_ref(), InstanceValues::Sparse(_))
        {
            visible.clear();
            visible.extend(resident.iter().enumerate().filter_map(|(slot, pose)| {
                (resident.slot_active(slot)
                    && self.view.contains(pose)
                    && resident.camera_distance_visible(slot, self.view.eye()))
                .then_some(slot as u32)
            }));
            return;
        }
        let Some(resident) = self.resident_instances().filter(|resident| {
            resident.has_camera_distances() || !resident.inactive_slots().is_empty()
        }) else {
            self.view.select(self.instances(), visible);
            return;
        };
        let instances = resident.as_slice();
        visible.clear();
        visible.extend(
            resident
                .active_slots()
                .filter(|&slot| {
                    self.view.contains(&instances[slot])
                        && resident.camera_distance_visible(slot, self.view.eye())
                })
                .map(|slot| slot as u32),
        );
    }

    pub fn has_nonopaque(&self) -> bool {
        match self.geometry {
            VisibilityGeometry::Cubes(instances) => {
                instances.iter().any(|instance| instance.color[3] < 1.0)
            }
            VisibilityGeometry::Mesh(_, instances) => instances.has_nonopaque,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let capacity = match self.geometry {
            VisibilityGeometry::Cubes(_) => MAX_VERTICES / VISIBILITY_INDICES.len(),
            VisibilityGeometry::Mesh(..) => MAX_RESIDENT_VISIBILITY_INSTANCES,
        };
        self.validate_capacity(capacity)
    }

    pub(super) fn validate_draws(&self, draws: &[Draw]) -> Result<()> {
        let Some(mesh) = self
            .mesh()
            .filter(|mesh| mesh.material_vertex_count().is_some())
        else {
            ensure!(
                draws.is_empty(),
                "untextured indexed mesh cannot have material draws"
            );
            return Ok(());
        };
        let mut covered = 0_u32;
        for draw in draws {
            ensure!(
                draw.first_vertex == covered
                    && draw.vertex_count > 0
                    && draw.vertex_count.is_multiple_of(3)
                    && draw.lighting_material_bindings().is_some(),
                "indexed material draws must cover consecutive triangle indices"
            );
            covered = covered
                .checked_add(draw.vertex_count)
                .context("indexed material draw range overflow")?;
        }
        mesh.0.lods.validate_draws(draws)?;
        if let Some(groups) = &mesh.0.groups {
            ensure!(
                draws
                    .iter()
                    .map(|draw| draw.vertex_count)
                    .eq(groups.draw_counts.iter().copied()),
                "indexed material draws must use the mesh group layout"
            );
        }
        ensure!(
            covered as usize == mesh.index_count(),
            "indexed material draws must cover the mesh"
        );
        Ok(())
    }

    pub fn validate_capacity(&self, capacity: usize) -> Result<()> {
        ensure!(
            self.instance_count() <= capacity,
            "visibility instances exceed the limit of {capacity}"
        );
        self.view.validate()?;
        if let VisibilityGeometry::Mesh(mesh, resident) = self.geometry {
            ensure!(
                mesh.draw_group_ends().len() == resident.group_ends().len(),
                "indexed geometry and instances must declare matching mesh groups"
            );
            ensure!(
                !resident.has_camera_distances() || mesh.wide_indices().is_some(),
                "camera distances require authored indexed geometry"
            );
            ensure!(
                resident.inactive_slots().is_empty() || mesh.wide_indices().is_some(),
                "inactive visibility slots require authored indexed geometry"
            );
            ensure!(
                resident.bases().is_empty() || mesh.wide_indices().is_some(),
                "instance bases require authored indexed geometry"
            );
        }
        if let VisibilityGeometry::Cubes(instances) = self.geometry {
            validate_instances(instances)?;
        }
        Ok(())
    }

    pub(crate) fn blend_pairs(&self, draws: &[Draw], blended: usize) -> usize {
        let Some((mesh, groups)) = self.mesh().zip(
            self.resident_instances()
                .and_then(|resident| resident.group_ranges(None)),
        ) else {
            return self.instance_count() * blended;
        };
        draws
            .iter()
            .enumerate()
            .filter(|(_, draw)| draw.alpha == crate::AlphaMode::Blend)
            .map(|(index, _)| groups.range(mesh.draw_group(index)).len())
            .sum()
    }

    pub(super) fn with_cpu_draw<T>(
        self,
        clear: [f32; 4],
        draw: impl FnOnce(Frame<'_>) -> Result<T>,
    ) -> Result<T> {
        let VisibilityGeometry::Cubes(instances) = self.geometry else {
            anyhow::bail!("indexed visibility requires an instanced renderer")
        };
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(instances.len() * VISIBILITY_INDICES.len())
            .context("allocate CPU visibility vertices")?;
        for instance in instances
            .iter()
            .filter(|instance| self.view.contains(instance))
        {
            let [x, y, z, half_size] = instance.center_half_size;
            for index in VISIBILITY_INDICES {
                let [vx, vy, vz, shade] = VISIBILITY_VERTICES[usize::from(index)];
                let [r, g, b, a] = instance.color;
                vertices.push(Vertex {
                    clip_position: self.view.transform([
                        x + vx * half_size,
                        y + vy * half_size,
                        z + vz * half_size,
                    ]),
                    color: [r * shade, g * shade, b * shade, a],
                    ..Default::default()
                });
            }
        }
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: vertices.len() as u32,
            texture: None,
            alpha: crate::AlphaMode::Opaque,
        }];
        draw(Frame {
            material_details: &[],
            material_uvs: &[],
            clear,
            vertices: &vertices,
            draws: if vertices.is_empty() { &[] } else { &draws },
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        })
    }
}

fn validate_instances(instances: &[VisibilityInstance]) -> Result<()> {
    for instance in instances {
        let [x, y, z, half_size] = instance.center_half_size;
        ensure!(
            [x, y, z, half_size].iter().all(|value| value.is_finite()) && half_size > 0.0,
            "invalid visibility bounds"
        );
        ensure!(
            instance
                .color
                .iter()
                .all(|value| (0.0..=1.0).contains(value)),
            "invalid visibility color"
        );
    }
    Ok(())
}

pub const VISIBILITY_VERTICES: [[f32; 4]; 24] = [
    [-1., -1., 1., 0.86],
    [1., -1., 1., 0.86],
    [1., 1., 1., 0.86],
    [-1., 1., 1., 0.86],
    [1., -1., -1., 0.65],
    [-1., -1., -1., 0.65],
    [-1., 1., -1., 0.65],
    [1., 1., -1., 0.65],
    [-1., -1., -1., 0.72],
    [-1., -1., 1., 0.72],
    [-1., 1., 1., 0.72],
    [-1., 1., -1., 0.72],
    [1., -1., 1., 0.55],
    [1., -1., -1., 0.55],
    [1., 1., -1., 0.55],
    [1., 1., 1., 0.55],
    [-1., 1., 1., 1.00],
    [1., 1., 1., 1.00],
    [1., 1., -1., 1.00],
    [-1., 1., -1., 1.00],
    [-1., -1., -1., 0.46],
    [1., -1., -1., 0.46],
    [1., -1., 1., 0.46],
    [-1., -1., 1., 0.46],
];

pub const VISIBILITY_INDICES: [u16; 36] = [
    0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15, 16, 17, 18,
    16, 18, 19, 20, 21, 22, 20, 22, 23,
];

#[cfg(test)]
mod tests;
