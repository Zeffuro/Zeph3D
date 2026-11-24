use std::{collections::HashMap, ops::Range};

use glam::{Mat4, Vec3, Vec4};
use zeph_rhi::{Extent, HdrMotion, LightingVertex, MotionVertex, Vertex};
use zeph_scene::EntityId;

use crate::materials::View;

use super::{MotionHistory, MotionSource, SceneFrame};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::presenter) struct HdrCorners {
    pub(in crate::presenter) flat: Vec<usize>,
    pub(in crate::presenter) materials: Vec<usize>,
}

#[derive(Default)]
pub(super) struct HdrSample {
    pub(super) clip: Option<Mat4>,
    pub(super) instances: HashMap<EntityId, HdrInstance>,
    pub(super) terrain_count: usize,
    flat: Vec<MotionVertex>,
    materials: Vec<MotionVertex>,
    corners: HdrCorners,
}

pub(super) struct HdrInstance {
    source: MotionSource,
    flat: Range<usize>,
    materials: Range<usize>,
}

impl HdrSample {
    pub(super) fn clear(&mut self) {
        self.clip = None;
        self.instances.clear();
        self.terrain_count = 0;
        self.flat.clear();
        self.materials.clear();
        self.corners.flat.clear();
        self.corners.materials.clear();
    }

    pub(super) fn covers(&self, frame: &SceneFrame<'_>) -> bool {
        frame.lighting.is_some_and(|lighting| {
            self.flat.len() == lighting.vertices.len()
                && self.materials.len() == frame.material_details.len()
                && !(self.flat.is_empty() && self.materials.is_empty())
        })
    }

    pub(super) fn frame(&self) -> HdrMotion<'_> {
        HdrMotion {
            flat: &self.flat,
            materials: &self.materials,
        }
    }
}

impl MotionHistory {
    pub(in crate::presenter) fn begin_hdr_view(
        &mut self,
        extent: Extent,
        camera: View,
        renderer: u64,
        project: u64,
    ) {
        self.begin_view(extent, camera, renderer, project);
        self.pending.hdr.clip = Some(camera.clip);
    }

    pub(in crate::presenter) fn hdr_corners(&mut self) -> &mut HdrCorners {
        &mut self.pending.hdr.corners
    }

    pub(in crate::presenter) fn record_hdr_terrain(&mut self, flat: &[LightingVertex]) {
        let count = flat.len();
        let old = &self.previous.hdr;
        let previous = (self.compatible() && old.terrain_count == count)
            .then(|| (&old.flat[..count], &old.corners.flat[..count]));
        let sample = &mut self.pending.hdr;
        sample.terrain_count = count;
        sample.corners.flat.extend(0..count);
        append_triangles(
            &mut sample.flat,
            sample.clip.unwrap(),
            flat,
            lighting_position,
            &sample.corners.flat,
            previous,
        );
    }

    pub(in crate::presenter) fn record_hdr(
        &mut self,
        entity: EntityId,
        source: Option<MotionSource>,
        (flat_start, material_start): (usize, usize),
        (flat, materials): (&[LightingVertex], &[Vertex]),
    ) {
        let old = &self.previous.hdr;
        let previous = self
            .compatible()
            .then(|| old.instances.get(&entity))
            .flatten()
            .filter(|span| {
                source
                    .as_ref()
                    .is_some_and(|source| span.source.matches(source))
            });
        let sample = &mut self.pending.hdr;
        let flat_range = flat_start..flat.len();
        let material_range = material_start..materials.len();
        let clip = sample.clip.unwrap();
        append_triangles(
            &mut sample.flat,
            clip,
            &flat[flat_range.clone()],
            lighting_position,
            &sample.corners.flat[flat_range.clone()],
            previous.map(|span| {
                (
                    &old.flat[span.flat.clone()],
                    &old.corners.flat[span.flat.clone()],
                )
            }),
        );
        append_triangles(
            &mut sample.materials,
            clip,
            &materials[material_range.clone()],
            |vertex| Vec4::from_array(vertex.clip_position),
            &sample.corners.materials[material_range.clone()],
            previous.map(|span| {
                (
                    &old.materials[span.materials.clone()],
                    &old.corners.materials[span.materials.clone()],
                )
            }),
        );
        if let Some(source) = source {
            sample.instances.insert(
                entity,
                HdrInstance {
                    source,
                    flat: flat_range,
                    materials: material_range,
                },
            );
        }
    }
}

fn lighting_position(vertex: &LightingVertex) -> Vec4 {
    Vec3::from_array(vertex.position).extend(1.0)
}

fn append_triangles<T>(
    output: &mut Vec<MotionVertex>,
    clip: Mat4,
    vertices: &[T],
    position: impl Fn(&T) -> Vec4,
    corners: &[usize],
    previous: Option<(&[MotionVertex], &[usize])>,
) {
    debug_assert_eq!(vertices.len(), corners.len());
    let mut previous = previous
        .into_iter()
        .flat_map(|(vertices, corners)| {
            vertices
                .as_chunks::<3>()
                .0
                .iter()
                .zip(corners.as_chunks::<3>().0)
        })
        .peekable();
    for (triangle, corners) in vertices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(corners.as_chunks::<3>().0)
    {
        // A winding reversal swaps only the last two corners of a source triangle.
        while previous.peek().is_some_and(|(_, old)| old[0] < corners[0]) {
            previous.next();
        }
        let current = triangle.each_ref().map(|vertex| clip * position(vertex));
        let old = previous
            .next_if(|(_, old)| old[0] == corners[0])
            .and_then(|(vertices, old)| {
                let matched = corners.map(|corner| {
                    old.iter()
                        .position(|&old| old == corner)
                        .map(|index| Vec4::from_array(vertices[index].current_clip))
                });
                let [Some(a), Some(b), Some(c)] = matched else {
                    return None;
                };
                [a, b, c]
                    .into_iter()
                    .all(Vec4::is_finite)
                    .then_some([a, b, c])
            });
        let valid = old.is_some() && current.into_iter().all(Vec4::is_finite);
        let previous = old.filter(|_| valid).unwrap_or(current);
        for (current, previous) in current.into_iter().zip(previous) {
            output.push(MotionVertex {
                current_clip: current.to_array(),
                previous_clip: previous.to_array(),
                history_valid: u32::from(valid),
            });
        }
    }
}
