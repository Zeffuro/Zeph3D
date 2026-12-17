use std::{ops::Range, sync::Arc};

use anyhow::{Result, ensure};

use crate::MAX_VERTICES;

use super::{
    AuthoredVertexStream, MAX_RESIDENT_VISIBILITY_INSTANCES, MeshData, MeshVertices,
    ResidentVisibilityInstances, VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh,
    lod::{LEVELS, MeshLodLayout},
};

pub const MAX_VISIBILITY_MESH_GROUPS: usize = 32;
pub const MAX_AUTHORED_GROUPS: usize = 10_000;
pub const MAX_AUTHORED_DRAW_COUNT: usize = 65_536;
pub const MAX_AUTHORED_INDEX_COUNT: usize = 8_000_000;
pub const MAX_AUTHORED_VERTEX_BYTES: usize = 224 * 1024 * 1024;
pub(super) const MAX_AUTHORED_VERTICES: usize =
    MAX_AUTHORED_VERTEX_BYTES / size_of::<VisibilityMaterialVertex>();

#[derive(Clone, Debug)]
pub(super) struct MeshGroups {
    pub(super) draw_ends: Box<[u32]>,
    group_by_draw: Box<[u16]>,
    pub(super) draw_counts: Box<[u32]>,
    pub(super) base_index_count: usize,
    pub(super) lods: Box<[MeshLodLayout]>,
    pub(super) levels: usize,
}

impl MeshGroups {
    fn draw_lookup(ends: &[u32]) -> Box<[u16]> {
        const { assert!(MAX_AUTHORED_GROUPS <= u16::MAX as usize) };
        const { assert!(MAX_VISIBILITY_MESH_GROUPS <= u16::MAX as usize) };
        let mut lookup = Vec::with_capacity(ends.last().copied().unwrap_or(0) as usize);
        for (group, &end) in ends.iter().enumerate() {
            lookup.resize(end as usize, group as u16);
        }
        lookup.into_boxed_slice()
    }

    fn matches_draw_groups(&self, groups: &[Vec<u32>]) -> bool {
        if self.draw_ends.len() != groups.len() {
            return false;
        }
        let mut start = 0;
        for (&end, group) in self.draw_ends.iter().zip(groups) {
            let end = end as usize;
            if self.draw_counts[start..end] != *group {
                return false;
            }
            start = end;
        }
        true
    }
}

impl VisibilityMesh {
    pub fn empty_authored() -> Self {
        Self(Arc::new(MeshData {
            vertices: MeshVertices::Authored(Default::default()),
            indices: Vec::new(),
            authored_indices: Some(Arc::new(Vec::new())),
            retained_vertices: None,
            lods: MeshLodLayout::default(),
            groups: None,
        }))
    }

    pub fn new_authored(
        vertices: Vec<VisibilityMaterialVertex>,
        indices: Vec<u32>,
        draw_groups: Vec<Vec<u32>>,
    ) -> Result<Self> {
        Self::from_authored_stream(
            AuthoredVertexStream::from_vertices(vertices),
            indices,
            draw_groups,
        )
    }

    pub fn from_authored_stream(
        vertices: AuthoredVertexStream,
        indices: Vec<u32>,
        draw_groups: Vec<Vec<u32>>,
    ) -> Result<Self> {
        Self::from_authored_index_data(vertices, Arc::new(indices), draw_groups, 0)
    }

    pub fn from_authored_stream_reusing_indices(
        vertices: AuthoredVertexStream,
        source: &Self,
        draw_groups: Vec<Vec<u32>>,
    ) -> Result<Self> {
        zeph_profile::scope!("Reuse authored index buffer");
        let Some(indices) = &source.0.authored_indices else {
            anyhow::bail!("index reuse requires an authored mesh");
        };
        let validated_vertex_count = source.material_vertex_count().unwrap();
        if vertices.retains_mesh(source, validated_vertex_count)
            && source
                .0
                .groups
                .as_ref()
                .is_some_and(|groups| groups.matches_draw_groups(&draw_groups))
        {
            return Ok(source.clone());
        }
        Self::from_authored_index_data(
            vertices,
            indices.clone(),
            draw_groups,
            validated_vertex_count,
        )
    }

    /// Replace vertices without changing index or draw layout.
    pub fn with_authored_vertices(&self, vertices: AuthoredVertexStream) -> Result<Self> {
        let count = vertices.len();
        ensure!(
            self.0.authored_indices.is_some() && self.material_vertex_count() == Some(count),
            "authored vertex replacement requires the original vertex count"
        );
        if vertices.retains_mesh(self, count) {
            return Ok(self.clone());
        }
        let (vertices, retained_vertices) = vertices.finish()?;
        let mut data = self.0.as_ref().clone();
        data.vertices = MeshVertices::Authored(vertices);
        data.retained_vertices = retained_vertices;
        Ok(Self(Arc::new(data)))
    }

    pub fn with_authored_triangle_updates<'a>(
        &self,
        updates: impl IntoIterator<Item = (Range<usize>, &'a [u32])>,
    ) -> Result<Self> {
        let Some(source) = &self.0.authored_indices else {
            anyhow::bail!("triangle updates require an authored mesh");
        };
        let count = self.material_vertex_count().unwrap();
        let mut indices = None;
        let mut end = 0;
        for (range, patch) in updates {
            ensure!(
                range.start >= end
                    && range.end <= source.len()
                    && !range.is_empty()
                    && range.start.is_multiple_of(3)
                    && range.len().is_multiple_of(3)
                    && range.len() == patch.len()
                    && patch.iter().all(|&index| (index as usize) < count),
                "invalid authored triangle update"
            );
            end = range.end;
            if source[range.clone()] != *patch {
                indices.get_or_insert_with(|| source.as_ref().clone())[range]
                    .copy_from_slice(patch);
            }
        }
        let Some(indices) = indices else {
            return Ok(self.clone());
        };
        let mut data = self.0.as_ref().clone();
        data.authored_indices = Some(Arc::new(indices));
        Ok(Self(Arc::new(data)))
    }

    fn from_authored_index_data(
        vertices: AuthoredVertexStream,
        indices: Arc<Vec<u32>>,
        draw_groups: Vec<Vec<u32>>,
        validated_vertex_count: usize,
    ) -> Result<Self> {
        zeph_profile::scope!("Validate authored indexed streams");
        validate_authored_group_count(draw_groups.len())?;
        ensure!(
            !vertices.is_empty() && vertices.len() <= MAX_AUTHORED_VERTICES,
            "authored indexed vertices exceed the {MAX_AUTHORED_VERTEX_BYTES}-byte limit"
        );
        ensure!(
            !indices.is_empty() && indices.len() <= MAX_AUTHORED_INDEX_COUNT,
            "authored geometry requires at most {MAX_AUTHORED_INDEX_COUNT} indices"
        );
        let draws = draw_groups.iter().map(Vec::len).sum::<usize>();
        ensure!(
            draws <= MAX_AUTHORED_DRAW_COUNT,
            "too many authored indexed draws"
        );
        let mut draw_ends = Vec::with_capacity(draw_groups.len());
        let mut draw_counts = Vec::with_capacity(draws);
        for counts in draw_groups {
            ensure!(
                !counts.is_empty()
                    && counts
                        .iter()
                        .all(|count| *count > 0 && count.is_multiple_of(3)),
                "each authored geometry group requires triangle draws"
            );
            draw_counts.extend(counts);
            draw_ends.push(draw_counts.len() as u32);
        }
        ensure!(
            draw_counts.iter().copied().map(u64::from).sum::<u64>() == indices.len() as u64,
            "authored indexed draws must cover the mesh"
        );
        ensure!(
            (validated_vertex_count != 0 && vertices.len() >= validated_vertex_count)
                || indices
                    .iter()
                    .all(|&index| (index as usize) < vertices.len()),
            "authored mesh index is outside the vertex stream"
        );
        let (vertices, retained_vertices) = vertices.finish()?;
        let base_index_count = indices.len();
        Ok(Self(Arc::new(MeshData {
            vertices: MeshVertices::Authored(vertices),
            indices: Vec::new(),
            authored_indices: Some(indices),
            retained_vertices,
            lods: MeshLodLayout::default(),
            groups: Some(Arc::new(MeshGroups {
                group_by_draw: MeshGroups::draw_lookup(&draw_ends),
                draw_ends: draw_ends.into(),
                draw_counts: draw_counts.into(),
                base_index_count,
                lods: Box::default(),
                levels: 1,
            })),
        })))
    }

    pub fn new_grouped(parts: Vec<(Self, Vec<u32>)>) -> Result<Self> {
        validate_group_count(parts.len())?;
        let base_index_count = parts
            .iter()
            .map(|(mesh, _)| mesh.indices().len())
            .sum::<usize>();
        ensure!(
            base_index_count <= MAX_VERTICES,
            "grouped visibility exceeds {MAX_VERTICES} base triangle indices"
        );
        let packed_index_count = parts
            .iter()
            .map(|(mesh, _)| mesh.all_indices().len())
            .sum::<usize>();
        ensure!(
            packed_index_count <= LEVELS * MAX_VERTICES,
            "grouped visibility detail indices exceed the packed index limit"
        );
        let mut vertices = Vec::new();
        let mut indices = Vec::with_capacity(packed_index_count);
        let mut detail_indices = Vec::with_capacity(packed_index_count - base_index_count);
        let mut draw_ends = Vec::with_capacity(parts.len());
        let mut draw_counts = Vec::new();
        let mut lods = Vec::with_capacity(parts.len());
        let mut levels = 1;
        for (mesh, counts) in parts {
            ensure!(
                mesh.0.groups.is_none(),
                "grouped visibility requires individual meshes"
            );
            let part_base = mesh.indices().len();
            let mesh = Arc::unwrap_or_clone(mesh.0);
            let MeshVertices::Material(part) = mesh.vertices else {
                anyhow::bail!("grouped visibility requires material vertices");
            };
            ensure!(
                !counts.is_empty()
                    && counts
                        .iter()
                        .all(|count| *count > 0 && count.is_multiple_of(3))
                    && counts.iter().map(|&count| u64::from(count)).sum::<u64>()
                        == part_base as u64,
                "grouped visibility draws must cover each mesh"
            );
            mesh.lods.validate_counts(&counts)?;
            ensure!(
                vertices.len() + part.len() <= usize::from(u16::MAX) + 1,
                "grouped visibility vertices exceed the 16-bit index limit"
            );
            let base = vertices.len() as u16;
            vertices.extend(part);
            let offset = base_index_count + detail_indices.len() - part_base;
            let mut part_lods = mesh.lods;
            levels = levels.max(part_lods.level_count());
            part_lods.offset_ranges(offset as u32);
            lods.push(part_lods);
            let mut part_indices = mesh.indices.into_iter().map(|index| base + index);
            indices.extend(part_indices.by_ref().take(part_base));
            detail_indices.extend(part_indices);
            draw_counts.extend(counts);
            draw_ends.push(draw_counts.len() as u32);
        }
        let mut packed = Self::new_textured(vertices, indices)?;
        let data = Arc::get_mut(&mut packed.0).unwrap();
        data.indices.extend(detail_indices);
        data.groups = Some(Arc::new(MeshGroups {
            group_by_draw: MeshGroups::draw_lookup(&draw_ends),
            draw_ends: draw_ends.into(),
            draw_counts: draw_counts.into(),
            base_index_count,
            lods: lods.into(),
            levels,
        }));
        Ok(packed)
    }

    pub fn draw_group_ends(&self) -> &[u32] {
        self.0
            .groups
            .as_ref()
            .map_or(&[], |groups| &groups.draw_ends)
    }

    #[inline]
    pub fn draw_group(&self, draw: usize) -> usize {
        let Some(groups) = &self.0.groups else {
            return 0;
        };
        groups
            .group_by_draw
            .get(draw)
            .map_or(groups.draw_ends.len(), |&group| usize::from(group))
    }

    pub(super) fn group_draw_start(&self, group: usize) -> usize {
        group
            .checked_sub(1)
            .map_or(0, |previous| self.draw_group_ends()[previous] as usize)
    }
}

impl ResidentVisibilityInstances {
    pub fn empty_authored() -> Self {
        Self {
            group_ends: Some(Arc::new(Vec::new())),
            ..Self::new(Vec::new()).expect("empty visibility instances")
        }
    }

    pub fn new_grouped(groups: Vec<Vec<VisibilityInstance>>, moving: bool) -> Result<Self> {
        validate_group_count(groups.len())?;
        Self::pack_groups(groups, moving)
    }

    pub fn new_authored_groups(groups: Vec<Vec<VisibilityInstance>>) -> Result<Self> {
        Self::pack_authored_groups(groups, false)
    }

    pub fn new_moving_authored_groups(groups: Vec<Vec<VisibilityInstance>>) -> Result<Self> {
        Self::pack_authored_groups(groups, true)
    }

    fn pack_authored_groups(groups: Vec<Vec<VisibilityInstance>>, moving: bool) -> Result<Self> {
        validate_authored_group_count(groups.len())?;
        Self::pack_groups(groups, moving)
    }

    fn pack_groups(groups: Vec<Vec<VisibilityInstance>>, moving: bool) -> Result<Self> {
        let count = groups.iter().map(Vec::len).sum();
        ensure!(
            count <= MAX_RESIDENT_VISIBILITY_INSTANCES,
            "resident visibility instances exceed the limit of {MAX_RESIDENT_VISIBILITY_INSTANCES}"
        );
        let mut instances = Vec::with_capacity(count);
        let mut group_ends = Vec::with_capacity(groups.len());
        for group in groups {
            instances.extend(group);
            group_ends.push(instances.len() as u32);
        }
        let mut resident = if moving {
            Self::new_moving(instances)?
        } else {
            Self::new(instances)?
        };
        resident.group_ends = Some(Arc::new(group_ends));
        Ok(resident)
    }

    pub fn group_ends(&self) -> &[u32] {
        self.group_ends.as_deref().map_or(&[], Vec::as_slice)
    }

    pub fn shares_authored_slot_order(&self, other: &Self) -> bool {
        self.group_ends
            .as_ref()
            .zip(other.group_ends.as_ref())
            .is_some_and(|(current, previous)| Arc::ptr_eq(current, previous))
    }

    pub fn group_for_slot(&self, slot: u32) -> usize {
        self.group_ends().partition_point(|&end| end <= slot)
    }

    /// Convert contiguous source groups to ranges in a compact list of sorted source IDs.
    /// Without a list, return ranges in the original resident buffer.
    pub fn group_ranges(&self, ids: Option<&[u32]>) -> Option<VisibilityGroupRanges> {
        let group_ends = self.group_ends.as_ref()?;
        let compact_end = |end| ids.map_or(end, |ids| ids.partition_point(|&id| id < end) as u32);
        if group_ends.len() > MAX_VISIBILITY_MESH_GROUPS {
            return Some(VisibilityGroupRanges {
                ends: GroupEnds::Wide(group_ends.iter().copied().map(compact_end).collect()),
            });
        }
        let mut ends = [0; MAX_VISIBILITY_MESH_GROUPS];
        for (slot, &end) in ends.iter_mut().zip(group_ends.iter()) {
            *slot = compact_end(end);
        }
        Some(VisibilityGroupRanges {
            ends: GroupEnds::Narrow(ends),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibilityGroupRanges {
    ends: GroupEnds,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GroupEnds {
    Narrow([u32; MAX_VISIBILITY_MESH_GROUPS]),
    Wide(Box<[u32]>),
}

impl VisibilityGroupRanges {
    pub fn range(&self, group: usize) -> Range<u32> {
        let ends: &[u32] = match &self.ends {
            GroupEnds::Narrow(ends) => ends,
            GroupEnds::Wide(ends) => ends,
        };
        let start = if group == 0 { 0 } else { ends[group - 1] };
        start..ends[group]
    }
}

fn validate_authored_group_count(count: usize) -> Result<()> {
    ensure!(
        (1..=MAX_AUTHORED_GROUPS).contains(&count),
        "authored indexed visibility requires 1..={MAX_AUTHORED_GROUPS} groups"
    );
    Ok(())
}

fn validate_group_count(count: usize) -> Result<()> {
    ensure!(
        (2..=MAX_VISIBILITY_MESH_GROUPS).contains(&count),
        "grouped visibility requires 2..={MAX_VISIBILITY_MESH_GROUPS} meshes"
    );
    Ok(())
}
