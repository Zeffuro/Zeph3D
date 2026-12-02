use std::collections::{HashMap, hash_map::Entry};

use anyhow::Result;
use glam::{Mat4, Vec2, Vec3, Vec4};
use zeph_asset::{AssetId, ImportedAlphaMode, MeshSidedness, MeshVertex, SkinAsset};
use zeph_rhi::{Extent, MAX_VERTICES, Vertex};
use zeph_scene::{DrawInstance, Visual};

use crate::{
    Project, character::CharacterScene, components::Outline, materials::View, skinned::SkinSample,
};

use super::{EntitySkins, SkinnedDraw};

const DEPTH_BIAS: f32 = 0.00001;
const MAX_PIXEL_WIDTH: f32 = 64.0;

impl Project {
    pub fn skinned_outline_unavailable(&self, id: &AssetId) -> Option<&'static str> {
        match self.animation_asset(id) {
            Some(asset) => unavailable(asset),
            None => Some("Load a cooked skinned model to draw its outline."),
        }
    }
}

fn unavailable(asset: &SkinAsset) -> Option<&'static str> {
    if asset.indices().len() > MAX_VERTICES || asset.vertices().len() > MAX_VERTICES {
        return Some("This skinned model exceeds the outline geometry limit.");
    }
    if asset
        .surfaces()
        .and_then(|surface| surface.materials.as_ref())
        .is_some_and(|materials| {
            materials
                .materials
                .iter()
                .any(|material| material.alpha_mode != ImportedAlphaMode::Opaque)
        })
    {
        return Some("The skinned outline requires opaque materials.");
    }
    None
}

pub(super) enum Prepared {
    Unsupported,
    Topology(Box<Topology>),
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
struct WeldKey {
    position: [u32; 3],
    weights: [(u16, u32); 4],
}

struct Triangle {
    points: [usize; 3],
    double: bool,
}

#[derive(Clone, Copy)]
struct Adjacent {
    face: usize,
    opposite: usize,
}

struct Edge {
    points: [usize; 2],
    first: Adjacent,
    second: Option<Adjacent>,
    nonmanifold: bool,
}

#[derive(Clone, Copy, Default)]
struct Point {
    clip: Vec4,
    pixels: Vec2,
    normals: Vec2,
    degree: usize,
}

struct ProjectedTriangle {
    points: [Vec2; 3],
    min: Vec2,
    max: Vec2,
    sign: f32,
}

pub(super) struct Topology {
    representatives: Vec<usize>,
    triangles: Vec<Triangle>,
    edges: Vec<Edge>,
    points: Vec<Point>,
    front: Vec<bool>,
    projected: Vec<ProjectedTriangle>,
    contour: Vec<([usize; 2], Vec2)>,
}

impl Topology {
    fn new(asset: &SkinAsset) -> Self {
        let mut representatives = Vec::new();
        let mut welds = HashMap::new();
        let mut welded = HashMap::new();
        let mut triangles = Vec::new();
        let mut edges = Vec::<Edge>::new();
        let mut edge_indices = HashMap::new();
        let mut add = |indices: &[u32], double| {
            for triangle in indices.as_chunks::<3>().0 {
                let points = triangle.map(|index| {
                    *welds.entry(index).or_insert_with(|| {
                        let source = asset.vertices()[index as usize];
                        let position = source.vertex.position.map(canonical_bits);
                        let mut weights = std::array::from_fn(|i| {
                            let weight = source.weights[i];
                            (
                                if weight == 0.0 { 0 } else { source.joints[i] },
                                canonical_bits(weight),
                            )
                        });
                        weights.sort_unstable();
                        *welded
                            .entry(WeldKey { position, weights })
                            .or_insert_with(|| {
                                representatives.push(index as usize);
                                representatives.len() - 1
                            })
                    })
                });
                if points[0] == points[1] || points[1] == points[2] || points[2] == points[0] {
                    continue;
                }
                let face = triangles.len();
                triangles.push(Triangle { points, double });
                for corner in 0..3 {
                    let a = points[corner];
                    let b = points[(corner + 1) % 3];
                    let opposite = points[(corner + 2) % 3];
                    let side = Adjacent { face, opposite };
                    match edge_indices.entry((a.min(b), a.max(b))) {
                        Entry::Vacant(slot) => {
                            slot.insert(edges.len());
                            edges.push(Edge {
                                points: [a, b],
                                first: side,
                                second: None,
                                nonmanifold: false,
                            });
                        }
                        Entry::Occupied(slot) => {
                            let edge = &mut edges[*slot.get()];
                            if edge.second.is_some() {
                                edge.nonmanifold = true;
                            } else {
                                edge.second = Some(side);
                            }
                        }
                    }
                }
            }
        };
        if let Some(surface) = asset.surfaces() {
            let mut start = 0;
            for primitive in &surface.primitives {
                let end = start + primitive.index_count;
                add(
                    &asset.indices()[start..end],
                    primitive.sidedness != MeshSidedness::Front,
                );
                start = end;
            }
        } else {
            add(asset.indices(), true);
        }
        let points = vec![Point::default(); representatives.len()];
        let front = vec![false; triangles.len()];
        let contour = Vec::with_capacity(edges.len());
        let projected = Vec::with_capacity(triangles.len());
        Self {
            representatives,
            triangles,
            edges,
            points,
            front,
            projected,
            contour,
        }
    }

    fn append(
        &mut self,
        deformed: &[MeshVertex],
        (view, model, extent): (View, Mat4, Extent),
        outline: Outline,
        vertices: &mut Vec<Vertex>,
    ) {
        if !extent.has_area() {
            return;
        }
        let viewport = Vec2::new(extent.width as f32, extent.height as f32) * 0.5;
        let clip = view.clip * model;
        for (point, &index) in self.points.iter_mut().zip(&self.representatives) {
            let clip = clip * Vec3::from_array(deformed[index].position).extend(1.0);
            *point = Point {
                clip,
                pixels: clip.truncate().truncate() * viewport / clip.w,
                ..Point::default()
            };
        }
        let mirrored = model.determinant().is_sign_negative();
        self.projected.clear();
        for (front, triangle) in self.front.iter_mut().zip(&self.triangles) {
            let points = triangle.points.map(|i| self.points[i]);
            let [a, b, c] = points.map(|point| point.pixels);
            let area = (b - a).perp_dot(c - a);
            *front = (area > 0.0) != mirrored;
            if (*front || triangle.double)
                && area.is_finite()
                && area.abs() >= 0.01
                && points
                    .iter()
                    .all(|point| point.clip.w > 0.0 && (0.0..=point.clip.w).contains(&point.clip.z))
            {
                self.projected.push(ProjectedTriangle {
                    points: [a, b, c],
                    min: a.min(b).min(c),
                    max: a.max(b).max(c),
                    sign: area.signum(),
                });
            }
        }
        let lens = Vec3::new(view.clip.x_axis.x, view.clip.y_axis.x, view.clip.z_axis.x).length();
        let scale = model
            .x_axis
            .truncate()
            .length()
            .max(model.y_axis.truncate().length())
            .max(model.z_axis.truncate().length());
        let pixel_scale = lens * scale * viewport.x * outline.width * 0.01;
        self.contour.clear();
        for edge in &self.edges {
            let Some(side) = self.visible_side(edge) else {
                continue;
            };
            let [a, b] = edge.points.map(|i| self.points[i]);
            let c = self.points[side.opposite];
            if [a, b, c]
                .iter()
                .any(|point| point.clip.w <= 0.0 || !point.pixels.is_finite())
            {
                continue;
            }
            let mut normal = (b.pixels - a.pixels).perp().normalize_or_zero();
            if normal == Vec2::ZERO {
                continue;
            }
            if normal.dot(c.pixels - a.pixels) > 0.0 {
                normal = -normal;
            }
            // An adjacent face can turn away inside the projected silhouette of another part.
            if [0.2, 0.5, 0.8].into_iter().all(|fraction| {
                let depth = a.clip.w + (b.clip.w - a.clip.w) * fraction;
                let width = (pixel_scale / depth).clamp(0.0, MAX_PIXEL_WIDTH);
                let probe = a.pixels.lerp(b.pixels, fraction) + normal * width;
                self.projected.iter().any(|face| face.contains(probe))
            }) {
                continue;
            }
            self.contour.push((edge.points, normal));
        }
        let capacity = MAX_VERTICES.saturating_sub(vertices.len()) / 6;
        if self.contour.len() > capacity {
            let length = |[a, b]: [usize; 2]| {
                self.points[a]
                    .pixels
                    .distance_squared(self.points[b].pixels)
            };
            self.contour.sort_unstable_by(|(a, _), (b, _)| {
                length(*b).total_cmp(&length(*a)).then_with(|| a.cmp(b))
            });
            self.contour.truncate(capacity);
        }
        for &(edge, normal) in &self.contour {
            for point in edge {
                self.points[point].normals += normal;
                self.points[point].degree += 1;
            }
        }
        for &([a, b], normal) in &self.contour {
            let inner = |i: usize| project(self.points[i], Vec2::ZERO, viewport, outline.rgba());
            let outer = |i: usize| {
                let point = self.points[i];
                let width = (pixel_scale / point.clip.w).clamp(0.0, MAX_PIXEL_WIDTH);
                let direction = point.join(normal);
                project(point, direction * width, viewport, outline.rgba())
            };
            vertices.extend([inner(a), inner(b), outer(a), outer(a), inner(b), outer(b)]);
        }
    }

    fn visible_side(&self, edge: &Edge) -> Option<Adjacent> {
        if edge.nonmanifold {
            return None;
        }
        let first = edge.first;
        let front = self.front[first.face];
        match edge.second {
            Some(other) if front != self.front[other.face] => {
                Some(if front { first } else { other })
            }
            Some(_) => None,
            None if front || self.triangles[first.face].double => Some(first),
            None => None,
        }
    }
}

impl ProjectedTriangle {
    fn contains(&self, point: Vec2) -> bool {
        if !self.min.cmple(point).all() || !self.max.cmpge(point).all() {
            return false;
        }
        let [a, b, c] = self.points;
        (b - a).perp_dot(point - a) * self.sign >= 0.0
            && (c - b).perp_dot(point - b) * self.sign >= 0.0
            && (a - c).perp_dot(point - c) * self.sign >= 0.0
    }
}

impl Point {
    fn join(self, fallback: Vec2) -> Vec2 {
        if self.degree == 2 {
            let average = self.normals.normalize_or_zero();
            let cosine = average.dot(fallback);
            if cosine >= 0.4 {
                return average / cosine;
            }
        }
        fallback
    }
}

fn canonical_bits(value: f32) -> u32 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

fn project(point: Point, offset: Vec2, viewport: Vec2, color: [f32; 4]) -> Vertex {
    let mut clip = point.clip;
    let offset = offset * clip.w / viewport;
    clip.x += offset.x;
    clip.y += offset.y;
    clip.z -= clip.w * DEPTH_BIAS;
    Vertex {
        clip_position: clip.to_array(),
        color,
        ..Default::default()
    }
}

impl SkinnedDraw {
    pub(super) fn prepare_outline(&mut self, asset: &SkinAsset) -> bool {
        let prepared = self.outline.get_or_insert_with(|| {
            if unavailable(asset).is_some() {
                Prepared::Unsupported
            } else {
                Prepared::Topology(Box::new(Topology::new(asset)))
            }
        });
        matches!(prepared, Prepared::Topology(_))
    }

    fn append_outline(
        &mut self,
        asset: &SkinAsset,
        sample: SkinSample,
        (view, model, extent): (View, Mat4, Extent),
        outline: Outline,
        vertices: &mut Vec<Vertex>,
    ) -> Result<()> {
        if let Some(Prepared::Topology(topology)) = &mut self.outline {
            let (deformed, _) = self.geometry.sample(asset, sample, false)?;
            topology.append(deformed, (view, model, extent), outline, vertices);
        }
        Ok(())
    }
}

pub(in crate::presenter) fn append(
    skins: &mut EntitySkins,
    instance: &DrawInstance,
    (sampled, cursor, character): (f64, f64, Option<&CharacterScene>),
    (view, extent): (View, Extent),
    outline: Outline,
    vertices: &mut Vec<Vertex>,
) -> Result<()> {
    let Visual::SkinnedEntity(slot) = instance.visual else {
        return Ok(());
    };
    let input = skins.sample(slot, instance.transform, sampled, cursor, character)?;
    input.draw.append_outline(
        input.asset,
        input.sample,
        (view, input.model, extent),
        outline,
        vertices,
    )
}
