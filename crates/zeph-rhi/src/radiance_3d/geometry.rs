use std::collections::{HashMap, hash_map::Entry};

use anyhow::{Context, Result, ensure};

use crate::{AlphaMode, LightingVertex, radiance_geometry::RadianceTriangle};

use super::{MaterialTriangle, TransportTexture};

const HEADER_WORDS: u32 = 8;
const NODE_WORDS: u32 = 8;
const TRIANGLE_WORDS: u32 = 20;
const LEAF: u32 = 1 << 31;
const LEAF_TRIANGLES: usize = 4;
const NORMAL_OFFSET: f32 = 0.001;
const MAX_RECEIVER_COORDINATE: f32 = 32_768.0;

#[derive(Clone, Copy)]
struct Bounds {
    lo: [f32; 3],
    hi: [f32; 3],
}

impl Bounds {
    fn include(self, other: Self) -> Self {
        Self {
            lo: std::array::from_fn(|axis| self.lo[axis].min(other.lo[axis])),
            hi: std::array::from_fn(|axis| self.hi[axis].max(other.hi[axis])),
        }
    }

    fn longest_axis(self) -> usize {
        let extent = |axis: usize| f64::from(self.hi[axis]) - f64::from(self.lo[axis]);
        (0..3)
            .max_by(|&left, &right| extent(left).total_cmp(&extent(right)))
            .unwrap()
    }
}

struct Primitive {
    id: u32,
    bounds: Bounds,
    centroid: [f64; 3],
}

fn has_area(positions: [[f32; 3]; 3]) -> bool {
    let [a, b, c] = positions.map(|position| position.map(f64::from));
    let ab = std::array::from_fn::<_, 3, _>(|axis| b[axis] - a[axis]);
    let ac = std::array::from_fn::<_, 3, _>(|axis| c[axis] - a[axis]);
    (0..3).any(|axis| {
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        ab[u] * ac[v] != ab[v] * ac[u]
    })
}

fn build(nodes: &mut Vec<[u32; NODE_WORDS as usize]>, primitives: &mut [Primitive], start: u32) {
    let index = nodes.len();
    nodes.push([0; NODE_WORDS as usize]);
    let bounds = primitives
        .iter()
        .fold(primitives[0].bounds, |bounds, primitive| {
            bounds.include(primitive.bounds)
        });

    let (first, second) = if primitives.len() <= LEAF_TRIANGLES {
        primitives.sort_unstable_by_key(|primitive| primitive.id);
        (LEAF | start, primitives.len() as u32)
    } else {
        let axis = bounds.longest_axis();
        let middle = primitives.len() / 2;
        primitives.select_nth_unstable_by(middle, |left, right| {
            left.centroid[axis]
                .total_cmp(&right.centroid[axis])
                .then_with(|| left.id.cmp(&right.id))
        });
        let (left, right) = primitives.split_at_mut(middle);
        build(nodes, left, start);
        build(nodes, right, start + middle as u32);
        // Preorder puts the left child next and the escape after the whole subtree.
        (index as u32 + 1, nodes.len() as u32)
    };
    let [lo_x, lo_y, lo_z] = bounds.lo.map(f32::to_bits);
    let [hi_x, hi_y, hi_z] = bounds.hi.map(f32::to_bits);
    nodes[index] = [lo_x, lo_y, lo_z, hi_x, hi_y, hi_z, first, second];
}

fn header(nodes: u32, triangles: u32) -> Result<[u32; HEADER_WORDS as usize]> {
    let triangle_offset = nodes
        .checked_mul(NODE_WORDS)
        .and_then(|words| HEADER_WORDS.checked_add(words))
        .context("radiance BVH exceeds u32 word indexing")?;
    let end = triangles
        .checked_mul(TRIANGLE_WORDS)
        .and_then(|words| triangle_offset.checked_add(words))
        .context("radiance geometry exceeds u32 word indexing")?;
    Ok([
        nodes,
        triangles,
        0,
        HEADER_WORDS,
        triangle_offset,
        end,
        0,
        0,
    ])
}

#[derive(Clone, Copy)]
pub(super) enum Triangles<'a> {
    Flat(&'a [RadianceTriangle]),
    Material {
        flat: &'a [RadianceTriangle],
        triangles: &'a [MaterialTriangle],
        textures: &'a [TransportTexture<'a>],
    },
}

impl<'a> Triangles<'a> {
    fn len(self) -> usize {
        match self {
            Self::Flat(triangles) => triangles.len(),
            Self::Material {
                flat, triangles, ..
            } => flat.len() + triangles.len(),
        }
    }

    fn at(self, id: usize) -> &'a RadianceTriangle {
        match self {
            Self::Flat(triangles) => &triangles[id],
            Self::Material {
                flat, triangles, ..
            } => {
                if let Some(triangle) = flat.get(id) {
                    triangle
                } else {
                    &triangles[id - flat.len()].triangle
                }
            }
        }
    }

    pub(super) fn iter(self) -> impl Iterator<Item = (usize, &'a RadianceTriangle)> {
        (0..self.len())
            .map(move |id| (id, self.at(id)))
            .filter(move |(_, triangle)| {
                matches!(self, Self::Flat(_)) || triangle.alpha != AlphaMode::Blend
            })
    }

    pub(super) fn pack(self) -> Result<Vec<u32>> {
        pack_geometry(self)
    }
}

#[cfg(test)]
fn pack(triangles: &[RadianceTriangle]) -> Result<Vec<u32>> {
    Triangles::Flat(triangles).pack()
}

pub(super) fn authored_ids(geometry: &[u32]) -> impl ExactSizeIterator<Item = usize> + '_ {
    geometry[geometry[4] as usize..geometry[5] as usize]
        .as_chunks::<{ TRIANGLE_WORDS as usize }>()
        .0
        .iter()
        .map(|record| record[19] as usize)
}

fn pack_geometry(triangles: Triangles<'_>) -> Result<Vec<u32>> {
    let triangle_count = u32::try_from(triangles.len()).context("too many radiance triangles")?;
    ensure!(triangle_count <= LEAF, "too many radiance triangles");
    header(0, triangle_count)?;
    let mut primitives = Vec::new();
    primitives
        .try_reserve_exact(triangles.len())
        .context("reserve radiance BVH primitives")?;
    for (id, triangle) in triangles.iter() {
        ensure!(
            matches!(triangles, Triangles::Material { .. }) || triangle.alpha == AlphaMode::Opaque,
            "radiance triangle {id} requires opaque coverage"
        );
        let positions = triangle.vertices.map(|vertex| vertex.position);
        ensure!(
            positions.iter().flatten().copied().all(f32::is_finite)
                && triangle
                    .vertices
                    .iter()
                    .flat_map(|vertex| vertex.emissive)
                    .all(f32::is_finite),
            "radiance triangle {id} has invalid positions or emission"
        );
        if !has_area(positions) {
            continue;
        }
        let bounds = positions
            .map(|position| Bounds {
                lo: position,
                hi: position,
            })
            .into_iter()
            .reduce(Bounds::include)
            .unwrap();
        primitives.push(Primitive {
            id: id as u32,
            bounds,
            centroid: std::array::from_fn(|axis| {
                positions
                    .iter()
                    .map(|point| f64::from(point[axis]))
                    .sum::<f64>()
                    / 3.0
            }),
        });
    }

    let mut nodes = Vec::new();
    if !primitives.is_empty() {
        // A median split with up to four triangles per leaf produces at most one node per triangle.
        nodes
            .try_reserve_exact(primitives.len())
            .context("reserve radiance BVH nodes")?;
        build(&mut nodes, &mut primitives, 0);
    }
    let header = header(nodes.len() as u32, primitives.len() as u32)?;
    let mut words = Vec::new();
    words
        .try_reserve_exact(header[5] as usize)
        .context("reserve packed radiance geometry")?;
    words.extend(header);
    words.extend(nodes.into_iter().flatten());
    for primitive in primitives {
        let triangle = triangles.at(primitive.id as usize);
        words.extend(
            triangle
                .vertices
                .iter()
                .flat_map(|vertex| vertex.position)
                .map(f32::to_bits),
        );
        words.extend(
            triangle
                .vertices
                .iter()
                .flat_map(|vertex| vertex.emissive)
                .map(f32::to_bits),
        );
        words.extend([u32::from(triangle.double_sided), primitive.id]);
    }
    Ok(words)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Receiver {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub orientation: [i16; 3],
}

fn canonical_zero(value: f32) -> f32 {
    if value == 0.0 { 0.0 } else { value }
}

fn offset_position(position: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
    let mut shifted = std::array::from_fn(|axis| position[axis] + NORMAL_OFFSET * normal[axis]);
    if shifted == position {
        // At large coordinates the world-space offset can be smaller than one representable step.
        let axis = (0..3)
            .max_by(|&left, &right| normal[left].abs().total_cmp(&normal[right].abs()))
            .unwrap();
        shifted[axis] = if normal[axis] > 0.0 {
            position[axis].next_up()
        } else {
            position[axis].next_down()
        };
    }
    shifted.map(canonical_zero)
}

#[derive(Clone, Copy)]
pub(super) struct MaterialStream<'a> {
    pub count: u32,
    pub triangle_starts: &'a [u32],
}

pub(super) type ReceiverKeys = HashMap<[[u32; 3]; 2], u32>;

#[cfg(test)]
pub(super) fn receivers(
    vertices: &[LightingVertex],
    triangles: Triangles<'_>,
    stream: Option<MaterialStream<'_>>,
) -> Result<(Vec<Receiver>, Vec<u32>)> {
    let (receivers, map, _) = receivers_with_keys(vertices, triangles, stream)?;
    Ok((receivers, map))
}

pub(super) fn receivers_with_keys(
    vertices: &[LightingVertex],
    triangles: Triangles<'_>,
    stream: Option<MaterialStream<'_>>,
) -> Result<(Vec<Receiver>, Vec<u32>, ReceiverKeys)> {
    ensure!(
        vertices.len().is_multiple_of(3) && u32::try_from(vertices.len()).is_ok(),
        "expected a flat radiance receiver triangle list"
    );
    let mut indices = HashMap::new();
    let mut receivers = Vec::new();
    let mut receiver_map = Vec::new();
    receiver_map
        .try_reserve_exact(vertices.len())
        .context("reserve radiance receiver map")?;
    for vertex in vertices {
        receiver_map.push(receiver(
            &mut receivers,
            &mut indices,
            vertex.position,
            vertex.normal,
        )?);
    }
    if let (Some(stream), Triangles::Material { triangles, .. }) = (stream, triangles) {
        let count = stream.count as usize;
        ensure!(
            count <= 3 * super::MAX_TRANSPORT_TRIANGLES
                && count.is_multiple_of(3)
                && stream.triangle_starts.len() == triangles.len(),
            "invalid 3D radiance material receiver stream"
        );
        let base = receiver_map.len();
        receiver_map.resize(base + 2 * count, u32::MAX);
        let mut end = 0;
        for (&start, material) in stream.triangle_starts.iter().zip(triangles) {
            let start = start as usize;
            ensure!(
                start.is_multiple_of(3) && start >= end && start + 3 <= count,
                "invalid 3D radiance material triangle start {start}"
            );
            end = start + 3;
            let triangle = &material.triangle;
            if triangle.alpha == AlphaMode::Blend {
                continue;
            }
            for (corner, vertex) in triangle.vertices.iter().enumerate() {
                let offset = base + 2 * (start + corner);
                receiver_map[offset] =
                    receiver(&mut receivers, &mut indices, vertex.position, vertex.normal)?;
                if triangle.double_sided {
                    receiver_map[offset + 1] = receiver(
                        &mut receivers,
                        &mut indices,
                        vertex.position,
                        vertex.normal.map(|v| -v),
                    )?;
                }
            }
        }
    }
    Ok((receivers, receiver_map, indices))
}

pub(super) fn receiver(
    receivers: &mut Vec<Receiver>,
    indices: &mut ReceiverKeys,
    position: [f32; 3],
    normal: [f32; 3],
) -> Result<u32> {
    let position = position.map(canonical_zero);
    let normal = normal.map(f64::from);
    let length = normal.iter().map(|value| value * value).sum::<f64>().sqrt();
    ensure!(
        position.into_iter().all(f32::is_finite) && length.is_finite() && length > 0.0,
        "invalid 3D radiance receiver position or normal"
    );
    let normal = normal.map(|value| canonical_zero((value / length) as f32));
    let key = [position.map(f32::to_bits), normal.map(f32::to_bits)];
    Ok(match indices.entry(key) {
        Entry::Occupied(entry) => *entry.get(),
        Entry::Vacant(entry) => {
            let shifted = offset_position(position, normal);
            ensure!(
                shifted
                    .into_iter()
                    .all(|value| value.abs() <= MAX_RECEIVER_COORDINATE),
                "3D radiance receiver exceeds the {MAX_RECEIVER_COORDINATE}-unit world range"
            );
            let receiver_id = receivers.len() as u32;
            receivers.push(Receiver {
                position: shifted,
                normal,
                // Equal eighth-unit bins confine normals to within 13 degrees of each other.
                orientation: normal.map(|value| (value * 8.0).round() as i16),
            });
            *entry.insert(receiver_id)
        }
    })
}

#[cfg(test)]
mod tests;
