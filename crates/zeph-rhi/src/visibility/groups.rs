use std::{ops::Range, sync::Arc};

use anyhow::{Result, ensure};

use crate::MAX_VERTICES;

use super::{
    MAX_RESIDENT_VISIBILITY_INSTANCES, MeshVertices, ResidentVisibilityInstances,
    VisibilityInstance, VisibilityMesh,
    lod::{LEVELS, MeshLodLayout},
};

pub const MAX_VISIBILITY_MESH_GROUPS: usize = 32;

#[derive(Clone, Debug)]
pub(super) struct MeshGroups {
    pub(super) draw_ends: Box<[u32]>,
    pub(super) draw_counts: Box<[u32]>,
    pub(super) base_index_count: usize,
    pub(super) lods: Box<[MeshLodLayout]>,
    pub(super) levels: usize,
}

impl VisibilityMesh {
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
        data.groups = Some(MeshGroups {
            draw_ends: draw_ends.into(),
            draw_counts: draw_counts.into(),
            base_index_count,
            lods: lods.into(),
            levels,
        });
        Ok(packed)
    }

    pub fn draw_group_ends(&self) -> &[u32] {
        self.0
            .groups
            .as_ref()
            .map_or(&[], |groups| &groups.draw_ends)
    }

    pub fn draw_group(&self, draw: usize) -> usize {
        self.draw_group_ends()
            .partition_point(|&end| (end as usize) <= draw)
    }

    pub(super) fn group_draw_start(&self, group: usize) -> usize {
        group
            .checked_sub(1)
            .map_or(0, |previous| self.draw_group_ends()[previous] as usize)
    }
}

impl ResidentVisibilityInstances {
    pub fn new_grouped(groups: Vec<Vec<VisibilityInstance>>, moving: bool) -> Result<Self> {
        validate_group_count(groups.len())?;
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

    pub fn group_for_slot(&self, slot: u32) -> usize {
        self.group_ends().partition_point(|&end| end <= slot)
    }

    /// Convert contiguous source groups to ranges in a compact list of sorted source IDs.
    /// Without a list, return ranges in the original resident buffer.
    pub fn group_ranges(&self, ids: Option<&[u32]>) -> Option<VisibilityGroupRanges> {
        let group_ends = self.group_ends.as_ref()?;
        let mut ends = [0; MAX_VISIBILITY_MESH_GROUPS];
        for (slot, &end) in ends.iter_mut().zip(group_ends.iter()) {
            *slot = ids.map_or(end, |ids| ids.partition_point(|&id| id < end) as u32);
        }
        Some(VisibilityGroupRanges { ends })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibilityGroupRanges {
    ends: [u32; MAX_VISIBILITY_MESH_GROUPS],
}

impl VisibilityGroupRanges {
    pub fn range(&self, group: usize) -> Range<u32> {
        let start = if group == 0 { 0 } else { self.ends[group - 1] };
        start..self.ends[group]
    }
}

fn validate_group_count(count: usize) -> Result<()> {
    ensure!(
        (2..=MAX_VISIBILITY_MESH_GROUPS).contains(&count),
        "grouped visibility requires 2..={MAX_VISIBILITY_MESH_GROUPS} meshes"
    );
    Ok(())
}
