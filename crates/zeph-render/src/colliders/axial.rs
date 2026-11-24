use std::{
    f32::consts::{FRAC_PI_2, PI},
    sync::LazyLock,
};

use glam::Vec3;
use zeph_rhi::Vertex;

use super::{ColliderDraw, circle_point};
use crate::materials::Surface;

const SIDES: usize = 16;
const CAP_BANDS: usize = 3;
const ARC_EDGES: usize = 8;
const OUTLINE: usize = 2 * (ARC_EDGES + 1);
const CAPSULE_VERTICES: usize = SIDES * (2 * CAP_BANDS) * 6;
const CYLINDER_VERTICES: usize = SIDES * 12;

pub(in crate::colliders) static CAPSULE: LazyLock<Vec<AxialVertex>> = LazyLock::new(|| {
    let mut vertices = Vec::with_capacity(CAPSULE_VERTICES);
    let last = 2 * CAP_BANDS + 1;
    for row in 0..last {
        for side in 0..SIDES {
            let a = capsule_point(row, side);
            let b = capsule_point(row, side + 1);
            let c = capsule_point(row + 1, side + 1);
            let d = capsule_point(row + 1, side);
            if row > 0 {
                vertices.extend([a, b, c]);
            }
            if row + 1 < last {
                vertices.extend([a, c, d]);
            }
        }
    }
    vertices
});

pub(in crate::colliders) static CYLINDER: LazyLock<Vec<AxialVertex>> = LazyLock::new(|| {
    let mut vertices = Vec::with_capacity(CYLINDER_VERTICES);
    for side in 0..SIDES {
        let current = radial(side);
        let next = radial(side + 1);
        let [a, b, c, d] =
            [(current, 1.0), (next, 1.0), (next, -1.0), (current, -1.0)].map(|(ring, cap)| {
                AxialVertex {
                    ring,
                    cap,
                    normal: ring,
                }
            });
        vertices.extend([a, b, c, a, c, d]);
        for (cap, start, end) in [(1.0, next, current), (-1.0, current, next)] {
            vertices.extend([Vec3::ZERO, start, end].map(|ring| AxialVertex {
                ring,
                cap,
                normal: Vec3::Y * cap,
            }));
        }
    }
    vertices
});

#[derive(Clone, Copy)]
pub(in crate::colliders) struct AxialVertex {
    ring: Vec3,
    cap: f32,
    normal: Vec3,
}

pub(in crate::colliders) fn solid(
    surface: &Surface,
    mesh: &[AxialVertex],
    half_height: f32,
    radius: f32,
    color: [f32; 4],
    vertices: &mut Vec<Vertex>,
) {
    vertices.extend(mesh.iter().map(|point| {
        surface.vertex(
            point.position(half_height, radius),
            point.normal,
            color,
            [0.0; 2],
        )
    }));
}

impl AxialVertex {
    fn position(&self, half_height: f32, radius: f32) -> Vec3 {
        self.ring * radius + Vec3::Y * (self.cap * half_height)
    }
}

fn capsule_point(row: usize, side: usize) -> AxialVertex {
    let top = row <= CAP_BANDS;
    let band = if top { row } else { row - 1 };
    let direction = radial(side);
    let normal = match band {
        0 => Vec3::Y,
        CAP_BANDS => direction,
        end if end == 2 * CAP_BANDS => Vec3::NEG_Y,
        _ => {
            let (sin, cos) = (band as f32 * FRAC_PI_2 / CAP_BANDS as f32).sin_cos();
            direction * sin + Vec3::Y * cos
        }
    };
    AxialVertex {
        ring: normal,
        cap: if top { 1.0 } else { -1.0 },
        normal,
    }
}

fn radial(side: usize) -> Vec3 {
    let point = circle_point(side % SIDES, SIDES, 1.0);
    Vec3::new(point.x, 0.0, point.y)
}

pub(super) fn capsule_outline(half_height: f32, radius: f32) -> [Vec3; OUTLINE] {
    std::array::from_fn(|index| {
        let (cap, edge) = if index <= ARC_EDGES {
            (1.0, index)
        } else {
            (-1.0, index - ARC_EDGES - 1)
        };
        let (sin, cos) = match edge {
            0 => (0.0, 1.0),
            ARC_EDGES => (0.0, -1.0),
            _ => (edge as f32 * PI / ARC_EDGES as f32).sin_cos(),
        };
        Vec3::new(cap * radius * cos, cap * (half_height + radius * sin), 0.0)
    })
}

pub(crate) const CAPSULE_2D_BUDGET: (usize, usize) = (OUTLINE * 3, OUTLINE * 6);
pub(crate) const CAPSULE_3D_BUDGET: (usize, usize) =
    (CAPSULE_VERTICES, (2 * OUTLINE + 2 * SIDES) * 6);
pub(crate) const CYLINDER_BUDGET: (usize, usize) = (CYLINDER_VERTICES, (2 * SIDES + 4) * 6);

fn rings(half_height: f32, radius: f32) -> [[Vec3; SIDES]; 2] {
    [-half_height, half_height]
        .map(|y| std::array::from_fn(|side| radial(side) * radius + Vec3::Y * y))
}

pub(super) fn capsule_wire(
    shape: &ColliderDraw,
    half_height: f32,
    radius: f32,
    vertices: &mut Vec<Vertex>,
) {
    let outline = capsule_outline(half_height, radius);
    shape.contour(&outline, vertices);
    shape.contour(&outline.map(|p| Vec3::new(0.0, p.y, p.x)), vertices);
    for ring in rings(half_height, radius) {
        shape.contour(&ring, vertices);
    }
}

pub(super) fn cylinder_wire(
    shape: &ColliderDraw,
    half_height: f32,
    radius: f32,
    vertices: &mut Vec<Vertex>,
) {
    let [bottom, top] = rings(half_height, radius);
    shape.contour(&bottom, vertices);
    shape.contour(&top, vertices);
    for side in (0..SIDES).step_by(SIDES / 4) {
        shape.edge(bottom[side], top[side], vertices);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axial_meshes_are_closed_with_outward_normals_and_match_their_budgets() {
        for (mesh, count, height) in [
            (&*CAPSULE, CAPSULE_VERTICES, 1.75),
            (&*CYLINDER, CYLINDER_VERTICES, 1.25),
        ] {
            assert_eq!(mesh.len(), count);
            let mut directed_edges = std::collections::BTreeMap::new();
            for triangle in mesh.as_chunks::<3>().0 {
                let [a, b, c] = [0, 1, 2].map(|i| triangle[i].position(1.25, 0.5));
                let face = (b - a).cross(c - a);
                for vertex in triangle {
                    assert!(face.dot(vertex.normal) > 0.0);
                }
                for (start, end) in [(a, b), (b, c), (c, a)] {
                    let key = |p: Vec3| p.to_array().map(|v| (v * 1e5).round() as i32);
                    *directed_edges
                        .entry((key(start), key(end)))
                        .or_insert(0_u32) += 1;
                }
            }
            for (&(a, b), count) in &directed_edges {
                assert_eq!(directed_edges.get(&(b, a)), Some(count));
            }
            let tip = mesh
                .iter()
                .map(|p| p.position(1.25, 0.5).y)
                .fold(0.0, f32::max);
            assert_eq!(tip, height);
        }
    }
}
