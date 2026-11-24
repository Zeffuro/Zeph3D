use std::{ops::Range, sync::Arc};

use anyhow::{Result, bail, ensure};

use crate::{Draw, Extent};

use super::{MeshVertices, VisibilityFrame, VisibilityInstance, VisibilityMesh};

pub(super) const LEVELS: usize = 4;

pub struct VisibilityLod {
    pub mesh: VisibilityMesh,
    pub error: f32,
    pub draw_counts: Vec<u32>,
}

#[derive(Clone, Debug)]
struct Tier {
    error: f32,
    draws: Box<[Range<u32>]>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct MeshLodLayout {
    base: Box<[u32]>,
    tiers: Box<[Tier]>,
}

impl MeshLodLayout {
    pub(super) fn level_count(&self) -> usize {
        1 + self.tiers.len()
    }

    pub(super) fn offset_ranges(&mut self, offset: u32) {
        for tier in &mut self.tiers {
            for range in &mut tier.draws {
                range.start += offset;
                range.end += offset;
            }
        }
    }

    pub(super) fn validate_counts(&self, counts: &[u32]) -> Result<()> {
        ensure!(
            self.tiers.is_empty() || self.base.as_ref() == counts,
            "grouped visibility draws must use each mesh's base LOD layout"
        );
        Ok(())
    }

    pub(super) fn base_count(&self) -> Option<usize> {
        self.tiers.first().map(|tier| tier.draws[0].start as usize)
    }

    pub(super) fn validate_draws(&self, draws: &[Draw]) -> Result<()> {
        if !self.tiers.is_empty() {
            ensure!(
                draws
                    .iter()
                    .map(|draw| draw.vertex_count)
                    .eq(self.base.iter().copied()),
                "indexed material draws must use the mesh LOD layout"
            );
        }
        Ok(())
    }
}

impl VisibilityMesh {
    pub fn lod_errors(&self) -> impl ExactSizeIterator<Item = f32> + '_ {
        self.lod_errors_for_group(0)
    }

    pub fn lod_errors_for_group(&self, group: usize) -> impl ExactSizeIterator<Item = f32> + '_ {
        self.lod_layout(group).tiers.iter().map(|tier| tier.error)
    }

    pub fn lod_level_count(&self) -> usize {
        self.0
            .groups
            .as_ref()
            .map_or_else(|| self.0.lods.level_count(), |groups| groups.levels)
    }

    fn lod_layout(&self, group: usize) -> &MeshLodLayout {
        self.0
            .groups
            .as_ref()
            .filter(|groups| !groups.lods.is_empty())
            .map_or(&self.0.lods, |groups| &groups.lods[group])
    }

    pub fn with_lods(self, base_draws: Vec<u32>, levels: Vec<VisibilityLod>) -> Result<Self> {
        if levels.is_empty() {
            return Ok(self);
        }
        ensure!(levels.len() < LEVELS, "too many indexed mesh detail levels");
        ensure!(
            self.0.lods.tiers.is_empty() && self.0.groups.is_none(),
            "mesh is grouped or already has indexed detail levels"
        );
        let valid_counts = |counts: &[u32], indices: usize| {
            !counts.is_empty()
                && counts
                    .iter()
                    .all(|count| *count > 0 && count.is_multiple_of(3))
                && counts.iter().map(|&count| u64::from(count)).sum::<u64>() == indices as u64
        };
        ensure!(
            valid_counts(&base_draws, self.indices().len()),
            "invalid base LOD index ranges"
        );
        ensure!(
            self.material_vertices().is_some() || base_draws.len() == 1,
            "shaded indexed meshes use one range"
        );
        let mut mesh = Arc::unwrap_or_clone(self.0);
        let mut tiers = Vec::with_capacity(levels.len());
        let mut prior = base_draws.clone();
        let mut prior_error = 0.0;
        for level in levels {
            ensure!(
                level.error.is_finite()
                    && level.error >= prior_error
                    && level.draw_counts.len() == prior.len()
                    && valid_counts(&level.draw_counts, level.mesh.indices().len())
                    && level.mesh.0.lods.tiers.is_empty()
                    && level.mesh.0.groups.is_none()
                    && level.draw_counts.iter().zip(&prior).all(|(a, b)| a <= b)
                    && level.draw_counts != prior,
                "invalid indexed mesh detail level"
            );
            prior_error = level.error;
            let level_mesh = Arc::unwrap_or_clone(level.mesh.0);
            let base_vertex = match (&mut mesh.vertices, level_mesh.vertices) {
                (MeshVertices::Shaded(base), MeshVertices::Shaded(level)) => {
                    extend_vertices(base, level)?
                }
                (MeshVertices::Material(base), MeshVertices::Material(level)) => {
                    extend_vertices(base, level)?
                }
                _ => bail!("indexed detail level vertex layout differs from the base mesh"),
            };
            let mut first = mesh.indices.len() as u32;
            let draws = level
                .draw_counts
                .iter()
                .map(|&count| {
                    let range = first..first + count;
                    first = range.end;
                    range
                })
                .collect();
            mesh.indices.extend(
                level_mesh
                    .indices
                    .into_iter()
                    .map(|index| base_vertex + index),
            );
            tiers.push(Tier {
                error: level.error,
                draws,
            });
            prior = level.draw_counts;
        }
        mesh.lods = MeshLodLayout {
            base: base_draws.into(),
            tiers: tiers.into(),
        };
        Ok(Self(Arc::new(mesh)))
    }

    pub fn lod_index_range(&self, tier: usize, draw: usize, base: Range<u32>) -> Range<u32> {
        if tier == 0 {
            base
        } else {
            let group = self.draw_group(draw);
            let draw = draw - self.group_draw_start(group);
            self.lod_layout(group).tiers[tier - 1].draws[draw].clone()
        }
    }
}

fn extend_vertices<T>(base: &mut Vec<T>, level: Vec<T>) -> Result<u16> {
    ensure!(
        base.len() + level.len() <= usize::from(u16::MAX) + 1,
        "packed indexed mesh levels exceed the 16-bit vertex limit"
    );
    let start = u16::try_from(base.len())?;
    base.extend(level);
    Ok(start)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisibilityLodView {
    clip: [[f32; 4]; 4],
    extent: Extent,
}

impl VisibilityLodView {
    pub fn from_clip(clip: [[f32; 4]; 4], extent: Extent) -> Self {
        Self { clip, extent }
    }

    pub fn extent(self) -> Extent {
        self.extent
    }

    pub fn clip_from_world(self) -> [[f32; 4]; 4] {
        self.clip
    }

    pub fn classifier(self, mesh: &VisibilityMesh) -> impl Fn(&VisibilityInstance) -> usize + '_ {
        self.classifier_for_group(mesh, 0)
    }

    pub fn classifier_for_group(
        self,
        mesh: &VisibilityMesh,
        group: usize,
    ) -> impl Fn(&VisibilityInstance) -> usize + '_ {
        let selector = self.selector(mesh.lod_layout(group));
        move |instance| selector.select(instance)
    }

    fn selector<'a>(&self, layout: &'a MeshLodLayout) -> Selector<'a> {
        let clip = self.clip;
        let row = |index: usize| [clip[0][index], clip[1][index], clip[2][index]];
        let metrics = |axis| {
            let v = row(axis);
            let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let sum = v.into_iter().map(f32::abs).sum::<f32>();
            (v, clip[3][axis], sum, norm)
        };
        let (depth, depth_center, depth_sum, depth_norm) = metrics(3);
        Selector {
            depth: (depth, depth_center, depth_sum, depth_norm),
            axes: [metrics(0), metrics(1)],
            pixels: [
                self.extent.width as f32 * 0.5,
                self.extent.height as f32 * 0.5,
            ],
            tiers: &layout.tiers,
        }
    }
}

type Axis = ([f32; 3], f32, f32, f32);

struct Selector<'a> {
    depth: Axis,
    axes: [Axis; 2],
    pixels: [f32; 2],
    tiers: &'a [Tier],
}

impl Selector<'_> {
    fn select(&self, instance: &VisibilityInstance) -> usize {
        if self.tiers.is_empty() {
            return 0;
        }
        let [x, y, z, half] = instance.center_half_size;
        let dot = |[a, b, c]: [f32; 3], bias| a * x + b * y + c * z + bias;
        let (depth, bias, reach, norm) = self.depth;
        let min_w = dot(depth, bias) - reach * half;
        if min_w <= f32::EPSILON || !min_w.is_finite() {
            return 0;
        }
        // Bound each screen-space derivative over the instance's unit cube.
        let error = |(row, bias, reach, row_norm): Axis, pixels| {
            let maximum = dot(row, bias).abs() + reach * half;
            (row_norm + maximum * norm / min_w) * (pixels * half / min_w)
        };
        let scale = error(self.axes[0], self.pixels[0]).max(error(self.axes[1], self.pixels[1]));
        if !scale.is_finite() {
            return 0;
        }
        self.tiers
            .iter()
            .rposition(|tier| tier.error * scale <= 1.0)
            .map_or(0, |index| index + 1)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisibilityLodRanges {
    first: [u32; LEVELS],
    additional: Vec<[u32; LEVELS]>,
}

impl VisibilityLodRanges {
    pub fn iter(&self) -> impl Iterator<Item = (usize, Range<u32>)> + '_ {
        self.iter_for_group(0)
    }

    pub fn iter_for_group(&self, group: usize) -> impl Iterator<Item = (usize, Range<u32>)> {
        let (start, ends) = match group {
            0 => (0, self.first),
            1 => (self.first[LEVELS - 1], self.additional[0]),
            _ => (
                self.additional[group - 2][LEVELS - 1],
                self.additional[group - 1],
            ),
        };
        std::iter::once(start)
            .chain(ends)
            .zip(ends)
            .enumerate()
            .filter_map(|(tier, (start, end))| (start < end).then_some((tier, start..end)))
    }
}

#[derive(Default)]
pub struct VisibilityLodBins {
    slots: [Vec<u32>; LEVELS],
    grouped_slots: Vec<[Vec<u32>; LEVELS]>,
}

impl VisibilityLodBins {
    pub fn partition(
        &mut self,
        frame: VisibilityFrame<'_>,
        visible: Option<&[u32]>,
        compact: &mut Vec<VisibilityInstance>,
        source_slots: &mut Vec<u32>,
    ) -> VisibilityLodRanges {
        if frame
            .mesh()
            .is_some_and(|mesh| !mesh.draw_group_ends().is_empty())
        {
            return self.partition_groups(frame, visible, compact, source_slots);
        }
        let selector = frame
            .lod_view
            .expect("indexed LOD was enabled")
            .selector(&frame.mesh().unwrap().0.lods);
        let instances = frame.instances();
        for slots in &mut self.slots {
            slots.clear();
        }
        let mut add = |slot: u32, instance: &VisibilityInstance| {
            self.slots[selector.select(instance)].push(slot)
        };
        if let Some(visible) = visible {
            for &slot in visible {
                add(slot, &instances[slot as usize]);
            }
        } else {
            for (slot, instance) in instances.iter().enumerate() {
                if frame.view.contains(instance) {
                    add(slot as u32, instance);
                }
            }
        }
        compact.clear();
        source_slots.clear();
        VisibilityLodRanges {
            first: append_group(&self.slots, instances, compact, source_slots),
            additional: Vec::new(),
        }
    }

    fn partition_groups(
        &mut self,
        frame: VisibilityFrame<'_>,
        visible: Option<&[u32]>,
        compact: &mut Vec<VisibilityInstance>,
        source_slots: &mut Vec<u32>,
    ) -> VisibilityLodRanges {
        let resident = frame.resident_instances().unwrap();
        let instances = resident.as_slice();
        let group_ends = resident.group_ends();
        let mesh = frame.mesh().unwrap();
        let view = frame.lod_view.expect("indexed LOD was enabled");
        if self.grouped_slots.len() < group_ends.len() {
            self.grouped_slots
                .resize_with(group_ends.len(), Default::default);
        }
        let bins = &mut self.grouped_slots[..group_ends.len()];
        for slots in bins.iter_mut().flatten() {
            slots.clear();
        }
        if let Some(visible) = visible {
            let selectors = (0..bins.len())
                .map(|group| view.classifier_for_group(mesh, group))
                .collect::<Vec<_>>();
            for &slot in visible {
                let group = resident.group_for_slot(slot);
                bins[group][selectors[group](&instances[slot as usize])].push(slot);
            }
        } else {
            let mut first = 0;
            for (group, (&end, bins)) in group_ends.iter().zip(bins.iter_mut()).enumerate() {
                let classify = view.classifier_for_group(mesh, group);
                for (offset, instance) in instances[first..end as usize].iter().enumerate() {
                    if frame.view.contains(instance) {
                        bins[classify(instance)].push((first + offset) as u32);
                    }
                }
                first = end as usize;
            }
        }
        compact.clear();
        source_slots.clear();
        let (first, rest) = bins.split_first().unwrap();
        VisibilityLodRanges {
            first: append_group(first, instances, compact, source_slots),
            additional: rest
                .iter()
                .map(|slots| append_group(slots, instances, compact, source_slots))
                .collect(),
        }
    }
}

fn append_group(
    slots: &[Vec<u32>; LEVELS],
    instances: &[VisibilityInstance],
    compact: &mut Vec<VisibilityInstance>,
    source_slots: &mut Vec<u32>,
) -> [u32; LEVELS] {
    std::array::from_fn(|tier| {
        let slots = &slots[tier];
        source_slots.extend_from_slice(slots);
        compact.extend(slots.iter().map(|&slot| instances[slot as usize]));
        compact.len() as u32
    })
}

impl VisibilityFrame<'_> {
    pub fn with_lod_extent(mut self, extent: Extent) -> Self {
        if extent.has_area() && self.mesh().is_some_and(|mesh| mesh.lod_level_count() > 1) {
            self.lod_view = Some(VisibilityLodView::from_clip(
                *self.view.clip_from_world(),
                extent,
            ));
        }
        self
    }

    pub fn lod_view(&self) -> Option<VisibilityLodView> {
        self.lod_view
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ResidentVisibilityInstances, VisibilityMaterialVertex, VisibilityView};
    use super::*;

    fn quad(indices: Vec<u16>) -> Result<VisibilityMesh> {
        VisibilityMesh::new(
            vec![
                [-0.8, -0.8, 0.0, 1.0],
                [0.8, -0.8, 0.0, 1.0],
                [0.8, 0.8, 0.0, 1.0],
                [-0.8, 0.8, 0.0, 1.0],
            ],
            indices,
        )
    }

    #[test]
    fn indexed_lod_preserves_base_ranges_and_compacts_visible_source_slots() -> Result<()> {
        let base = quad(vec![0, 1, 2, 0, 2, 3])?;
        let reduced = quad(vec![0, 1, 2])?;
        let invalid = VisibilityLod {
            mesh: reduced.clone(),
            error: f32::NAN,
            draw_counts: vec![3],
        };
        assert!(base.clone().with_lods(vec![6], vec![invalid]).is_err());
        let mesh = base.with_lods(
            vec![6],
            vec![VisibilityLod {
                mesh: reduced,
                error: 0.02,
                draw_counts: vec![3],
            }],
        )?;
        assert_eq!(mesh.indices(), &[0, 1, 2, 0, 2, 3]);
        assert_eq!(mesh.all_indices(), &[0, 1, 2, 0, 2, 3, 4, 5, 6]);
        let instance = |x, half| VisibilityInstance {
            center_half_size: [x, 0.0, 0.5, half],
            color: [1.0; 4],
        };
        let residents = super::super::ResidentVisibilityInstances::new(vec![
            instance(0.0, 0.125),
            instance(0.0, 0.5),
            instance(4.0, 0.125),
            instance(-0.2, 0.125),
        ])?;
        let clip = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let camera = VisibilityView::new(clip)?;
        let frame = VisibilityFrame::with_mesh(camera, &mesh, &residents).with_lod_extent(Extent {
            width: 256,
            height: 128,
        });
        let mut bins = VisibilityLodBins::default();
        let (mut compact, mut slots) = (Vec::new(), Vec::new());
        let ranges = bins.partition(frame, None, &mut compact, &mut slots);
        assert_eq!(slots, [1, 0, 3]);
        assert_eq!(ranges.iter().collect::<Vec<_>>(), [(0, 0..1), (1, 1..3)]);
        assert_eq!(mesh.lod_index_range(1, 0, 0..6), 6..9);
        assert_eq!(compact[0].center_half_size[3], 0.5);
        let smaller = frame.with_lod_extent(Extent {
            width: 32,
            height: 32,
        });
        let ranges = bins.partition(smaller, None, &mut compact, &mut slots);
        assert_eq!(slots, [0, 1, 3]);
        assert_eq!(ranges.iter().collect::<Vec<_>>(), [(1, 0..3)]);
        let ranges = bins.partition(frame, Some(&[]), &mut compact, &mut slots);
        assert_eq!(ranges.iter().count(), 0);
        assert!(compact.is_empty() && slots.is_empty());
        Ok(())
    }

    #[test]
    fn mixed_indexed_lods_pack_base_and_detail_ranges_and_keep_independent_thresholds() -> Result<()>
    {
        let part = |indices| {
            VisibilityMesh::new_textured(
                [[-0.8, -0.8], [0.8, -0.8], [0.8, 0.8], [-0.8, 0.8]]
                    .map(|[x, y]| VisibilityMaterialVertex {
                        position: [x, y, 0.0],
                        normal_roughness: [0.0, 0.0, 1.0, 1.5],
                        ..Default::default()
                    })
                    .to_vec(),
                indices,
            )
        };
        let detailed = |error| -> Result<_> {
            part(vec![0, 1, 2, 0, 2, 3])?.with_lods(
                vec![6],
                vec![VisibilityLod {
                    mesh: part(vec![0, 1, 2])?,
                    error,
                    draw_counts: vec![3],
                }],
            )
        };
        let a = detailed(0.03)?;
        let b = detailed(0.11)?;
        let c = part(vec![0, 1, 2])?;
        assert!(
            VisibilityMesh::new_grouped(vec![(a.clone(), vec![3, 3]), (c.clone(), vec![3])])
                .is_err()
        );
        let mesh = VisibilityMesh::new_grouped(vec![(a, vec![6]), (b, vec![6]), (c, vec![3])])?;
        assert_eq!(mesh.lod_level_count(), 2);
        assert_eq!(mesh.draw_group_ends(), [1, 2, 3]);
        assert_eq!(
            mesh.indices(),
            [0, 1, 2, 0, 2, 3, 8, 9, 10, 8, 10, 11, 16, 17, 18]
        );
        assert_eq!(&mesh.all_indices()[15..], [4, 5, 6, 12, 13, 14]);
        assert_eq!(mesh.lod_index_range(1, 0, 0..6), 15..18);
        assert_eq!(mesh.lod_index_range(1, 1, 6..12), 18..21);
        assert_eq!(mesh.lod_errors_for_group(2).len(), 0);

        let residents = ResidentVisibilityInstances::new_grouped(
            [-0.4, 0.0, 0.4]
                .map(|x| {
                    vec![VisibilityInstance {
                        center_half_size: [x, 0.0, 0.5, 0.4],
                        color: [1.0; 4],
                    }]
                })
                .into(),
            true,
        )?;
        let clip = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
        let frame = VisibilityFrame::with_mesh(VisibilityView::new(clip)?, &mesh, &residents)
            .with_lod_extent(Extent {
                width: 64,
                height: 64,
            });
        let mut bins = VisibilityLodBins::default();
        let (mut compact, mut slots) = (Vec::new(), Vec::new());
        let ranges = bins.partition(frame, Some(&[2, 1, 0]), &mut compact, &mut slots);
        assert_eq!(slots, [0, 1, 2]);
        assert_eq!(ranges.iter_for_group(0).collect::<Vec<_>>(), [(1, 0..1)]);
        assert_eq!(ranges.iter_for_group(1).collect::<Vec<_>>(), [(0, 1..2)]);
        assert_eq!(ranges.iter_for_group(2).collect::<Vec<_>>(), [(0, 2..3)]);
        let smaller = frame.with_lod_extent(Extent {
            width: 32,
            height: 32,
        });
        let ranges = bins.partition(smaller, None, &mut compact, &mut slots);
        assert_eq!(ranges.iter_for_group(1).collect::<Vec<_>>(), [(1, 1..2)]);
        let ranges = bins.partition(frame, Some(&[2]), &mut compact, &mut slots);
        assert_eq!(slots, [2]);
        assert_eq!(ranges.iter_for_group(0).count(), 0);
        assert_eq!(ranges.iter_for_group(1).count(), 0);
        assert_eq!(ranges.iter_for_group(2).collect::<Vec<_>>(), [(0, 0..1)]);
        Ok(())
    }
}
