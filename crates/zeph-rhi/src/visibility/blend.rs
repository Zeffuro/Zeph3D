use std::ops::Range;

use anyhow::{Context, Result, ensure};

use crate::{
    AlphaMode, AuthoredVertexCopy, Draw, Frame, ResidentVisibilityInstances, VisibilityGroupRanges,
    VisibilityInstance, VisibilityMesh, VisibilityView,
};

pub const MAX_INDEXED_BLEND_INSTANCES: usize = 1_048_576;
type Matrix = [[f32; 4]; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IndexedTransparency {
    #[default]
    Sorted,
    Weighted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedBlendRun {
    pub draw_index: usize,
    pub first_instance: u32,
    pub instance_count: u32,
}

#[derive(Default)]
pub struct IndexedBlend {
    mesh: Option<VisibilityMesh>,
    camera_occlusion: Vec<bool>,
    projection: Option<(
        ResidentVisibilityInstances,
        VisibilityView,
        IndexedTransparency,
    )>,
    ranges: Vec<BlendRange>,
    visible: Vec<u32>,
    order: Vec<BlendEntry>,
    instances: Vec<VisibilityInstance>,
    basis_vertices: Vec<[[f32; 4]; 3]>,
    runs: Vec<IndexedBlendRun>,
    revision: u64,
}

struct BlendRange {
    draw_index: usize,
    first: u32,
    count: u32,
    geometry: BlendGeometry,
    group: usize,
}

struct BlendGeometry {
    center: [f64; 3],
    vertices: Range<usize>,
}

impl BlendGeometry {
    fn is_retained(&self, copies: &[AuthoredVertexCopy]) -> bool {
        copies.iter().any(|copy| {
            copy.destination == copy.source.start
                && copy.source.start <= self.vertices.start
                && self.vertices.end <= copy.source.end
        })
    }
}

struct BlendEntry {
    depth: f64,
    instance: u32,
    range: u32,
}

impl IndexedBlend {
    pub fn prepare(&mut self, frame: Frame<'_>) -> Result<()> {
        let mode = frame
            .visibility
            .map_or(IndexedTransparency::Sorted, |batch| batch.transparency());
        self.prepare_for(frame, mode)
    }

    pub fn prepare_for(&mut self, frame: Frame<'_>, mode: IndexedTransparency) -> Result<()> {
        let draws = frame
            .draws
            .iter()
            .enumerate()
            .filter(|(_, draw)| draw.alpha == AlphaMode::Blend);
        if draws.clone().next().is_none() {
            if self.projection.take().is_some() || !self.runs.is_empty() {
                self.instances.clear();
                self.basis_vertices.clear();
                self.runs.clear();
                self.revision = self.revision.wrapping_add(1);
            }
            return Ok(());
        }
        let batch = frame.visibility.context("missing indexed blend batch")?;
        let mesh = batch.mesh().context("missing indexed blend mesh")?;
        let resident = batch
            .resident_instances()
            .context("missing indexed blend instances")?;
        {
            zeph_profile::scope!("Validate indexed blend groups");
            if !mesh.draw_group_ends().is_empty() {
                batch.validate()?;
                batch.validate_draws(frame.draws)?;
            }
        }
        let clip = batch.view.clip_from_world();
        let same_mesh = self
            .mesh
            .as_ref()
            .is_some_and(|cached| cached.same_allocation(mesh));
        let same_ranges = self
            .ranges
            .iter()
            .map(|range| (range.draw_index, range.first, range.count))
            .eq(draws
                .clone()
                .map(|(index, draw)| (index, draw.first_vertex, draw.vertex_count)));
        if same_mesh
            && same_ranges
            && self.camera_occlusion == batch.camera_occlusion()
            && self
                .projection
                .as_ref()
                .is_some_and(|(current, view, cached_mode)| {
                    current.same_allocation(resident)
                        && view.clip_from_world() == clip
                        && (!resident.has_camera_distances() || view.eye() == batch.view.eye())
                        && *cached_mode == mode
                })
        {
            return Ok(());
        }
        self.projection = None;
        batch
            .camera_occlusion()
            .clone_into(&mut self.camera_occlusion);
        if !(same_mesh && same_ranges) {
            self.update_ranges(mesh, draws, same_ranges)?;
        }

        let pairs = batch.blend_pairs(frame.draws, self.ranges.len());
        ensure!(
            pairs <= MAX_INDEXED_BLEND_INSTANCES,
            "indexed blend batch exceeds the {MAX_INDEXED_BLEND_INSTANCES} instance-range limit"
        );
        batch.select_camera(&mut self.visible);
        self.runs.clear();
        self.instances.clear();
        self.basis_vertices.clear();
        let groups = {
            zeph_profile::scope!("Compact indexed blend groups");
            resident.group_ranges(Some(&self.visible))
        };
        match mode {
            IndexedTransparency::Sorted => {
                self.order_by_depth(clip, resident, groups.as_ref(), resident.group_ends().len())?;
            }
            IndexedTransparency::Weighted => self.batch_by_range(resident, groups.as_ref())?,
        }
        self.projection = Some((resident.clone(), batch.view, mode));
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    fn update_ranges<'a>(
        &mut self,
        mesh: &VisibilityMesh,
        draws: impl Iterator<Item = (usize, &'a Draw)>,
        same_ranges: bool,
    ) -> Result<()> {
        zeph_profile::scope!("Update indexed blend centers");
        let previous = self.mesh.take();
        let copies = previous.as_ref().and_then(|previous| {
            let indices = mesh.wide_indices()?;
            let prior_indices = previous.wide_indices()?;
            (same_ranges && std::ptr::eq(indices, prior_indices))
                .then(|| mesh.authored_vertex_copies(previous))
                .flatten()
        });
        if let Some(copies) = copies {
            for (range, (index, draw)) in self.ranges.iter_mut().zip(draws) {
                if !range.geometry.is_retained(copies) {
                    range.geometry = range_geometry(mesh, draw)?;
                }
                range.group = mesh.draw_group(index);
            }
        } else {
            self.ranges.clear();
            for (index, draw) in draws {
                self.ranges.push(BlendRange {
                    draw_index: index,
                    first: draw.first_vertex,
                    count: draw.vertex_count,
                    geometry: range_geometry(mesh, draw)?,
                    group: mesh.draw_group(index),
                });
            }
        }
        self.mesh = Some(mesh.clone());
        Ok(())
    }

    fn batch_by_range(
        &mut self,
        instances: &ResidentVisibilityInstances,
        groups: Option<&VisibilityGroupRanges>,
    ) -> Result<()> {
        if self.visible.is_empty() {
            return Ok(());
        }
        self.instances
            .try_reserve(self.visible.len())
            .context("allocate weighted blend instances")?;
        self.instances.extend(
            self.visible
                .iter()
                .map(|&id| *instances.instance(id as usize)),
        );
        if !instances.bases().is_empty() {
            self.basis_vertices
                .try_reserve(self.visible.len())
                .context("allocate weighted blend bases")?;
            self.basis_vertices.extend(
                self.visible
                    .iter()
                    .map(|&id| instances.basis_vertex_columns(id as usize)),
            );
        }
        self.runs.extend(self.ranges.iter().filter_map(|range| {
            let instances = groups.map_or(0..self.instances.len() as u32, |groups| {
                groups.range(range.group)
            });
            (!instances.is_empty()).then_some(IndexedBlendRun {
                draw_index: range.draw_index,
                first_instance: instances.start,
                instance_count: instances.end - instances.start,
            })
        }));
        Ok(())
    }

    fn order_by_depth(
        &mut self,
        clip: &Matrix,
        instances: &ResidentVisibilityInstances,
        groups: Option<&VisibilityGroupRanges>,
        group_count: usize,
    ) -> Result<()> {
        let entries = groups.map_or(self.visible.len() * self.ranges.len(), |groups| {
            self.ranges
                .iter()
                .map(|range| groups.range(range.group).len())
                .sum()
        });
        self.order.clear();
        self.order
            .try_reserve(entries)
            .context("allocate indexed blend order")?;
        let forward = depth_direction(clip);
        let mut append = |ids: &[u32], ranges: Range<usize>| {
            for &id in ids {
                let [x, y, z, half] = instances
                    .instance(id as usize)
                    .center_half_size
                    .map(f64::from);
                let origin = dot([x, y, z], forward);
                let basis = instances.basis(id as usize);
                self.order.extend(
                    ranges
                        .clone()
                        .map(|range| (range, &self.ranges[range]))
                        .map(|(range, primitive)| BlendEntry {
                            depth: origin
                                + match basis {
                                    Some(basis) => {
                                        dot(basis.offset_f64(primitive.geometry.center), forward)
                                    }
                                    None => half * dot(primitive.geometry.center, forward),
                                },
                            instance: id,
                            range: range as u32,
                        }),
                );
            }
        };
        if let Some(groups) = groups {
            let mut first = 0;
            for group in 0..group_count {
                let end = self.ranges.partition_point(|range| range.group <= group);
                let ids = groups.range(group);
                if first < end {
                    append(
                        &self.visible[ids.start as usize..ids.end as usize],
                        first..end,
                    );
                }
                first = end;
            }
        } else {
            append(&self.visible, 0..self.ranges.len());
        }
        self.order.sort_unstable_by(|a, b| {
            b.depth
                .total_cmp(&a.depth)
                .then(a.instance.cmp(&b.instance))
                .then(a.range.cmp(&b.range))
        });
        self.instances
            .try_reserve(entries)
            .context("allocate sorted indexed blend instances")?;
        let affine = !instances.bases().is_empty();
        if affine {
            self.basis_vertices
                .try_reserve(entries)
                .context("allocate sorted blend bases")?;
        }
        for entry in &self.order {
            let draw_index = self.ranges[entry.range as usize].draw_index;
            if let Some(run) = self
                .runs
                .last_mut()
                .filter(|run| run.draw_index == draw_index)
            {
                run.instance_count += 1;
            } else {
                self.runs.push(IndexedBlendRun {
                    draw_index,
                    first_instance: self.instances.len() as u32,
                    instance_count: 1,
                });
            }
            self.instances
                .push(*instances.instance(entry.instance as usize));
            if affine {
                self.basis_vertices
                    .push(instances.basis_vertex_columns(entry.instance as usize));
            }
        }
        Ok(())
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn instances(&self) -> &[VisibilityInstance] {
        &self.instances
    }

    pub fn basis_vertices(&self) -> &[[[f32; 4]; 3]] {
        &self.basis_vertices
    }

    pub fn runs(&self) -> &[IndexedBlendRun] {
        &self.runs
    }

    pub fn visible_ids(&self) -> Option<&[u32]> {
        self.projection.as_ref().map(|_| self.visible.as_slice())
    }
}

fn range_geometry(mesh: &VisibilityMesh, draw: &Draw) -> Result<BlendGeometry> {
    let mut vertex = mesh
        .material_vertex_reader()
        .context("missing indexed blend vertices")?;
    let first = draw.first_vertex;
    let end = first
        .checked_add(draw.vertex_count)
        .context("indexed blend range overflow")?;
    let range = first as usize..end as usize;
    ensure!(!range.is_empty(), "empty indexed blend range");
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut first_vertex = usize::MAX;
    let mut last_vertex = 0;
    let mut add = |index: usize| {
        first_vertex = first_vertex.min(index);
        last_vertex = last_vertex.max(index);
        for (axis, value) in vertex(index).position.into_iter().enumerate() {
            min[axis] = min[axis].min(value);
            max[axis] = max[axis].max(value);
        }
    };
    if let Some(indices) = mesh.wide_indices() {
        for &index in indices.get(range).context("invalid indexed blend range")? {
            add(index as usize);
        }
    } else {
        for &index in mesh
            .indices()
            .get(range)
            .context("invalid indexed blend range")?
        {
            add(usize::from(index));
        }
    }
    Ok(BlendGeometry {
        center: std::array::from_fn(|axis| f64::from(min[axis] + max[axis]) * 0.5),
        vertices: first_vertex..last_vertex + 1,
    })
}

fn depth_direction(clip: &Matrix) -> [f64; 3] {
    // Perspective depth increases with clip W. Orthographic reverse-Z decreases with clip Z.
    let perspective = std::array::from_fn(|axis| f64::from(clip[axis][3]));
    if perspective == [0.0; 3] {
        std::array::from_fn(|axis| -f64::from(clip[axis][2]))
    } else {
        perspective
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[cfg(test)]
mod tests;
