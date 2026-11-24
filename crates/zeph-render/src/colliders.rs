use std::f32::consts::TAU;

use glam::{Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use zeph_rhi::{Extent, Vertex};

use crate::{
    geometry, materials,
    scene_physics::{
        ConstraintMotion, Physics2d, Physics3d, PhysicsCollider as Collider, PhysicsConstraint,
        PhysicsHinge,
    },
};

mod axial;
pub(super) use axial::{CAPSULE_2D_BUDGET, CAPSULE_3D_BUDGET, CYLINDER_BUDGET};

pub(super) const CIRCLE_EDGES: usize = 32;
pub(super) const SPHERE_EDGES: usize = 24;
const SQUARE: [Vec3; 4] = [
    Vec3::new(-1.0, -1.0, 0.0),
    Vec3::new(1.0, -1.0, 0.0),
    Vec3::new(1.0, 1.0, 0.0),
    Vec3::new(-1.0, 1.0, 0.0),
];

pub(super) fn draw_2d(
    scene: &Physics2d,
    index: usize,
    model: Mat4,
    canvas: Extent,
    debug: bool,
    vertices: &mut Vec<Vertex>,
) {
    let body = &scene.bodies[index];
    let shape = ColliderDraw {
        projection: projection_2d(canvas) * model,
        canvas,
        color: color(body.color, debug),
    };
    match body.collider {
        Collider::Box {
            half_extents: [x, y],
        } => {
            let corners = SQUARE.map(|point| point * Vec3::new(x, y, 1.0));
            if debug {
                shape.contour(&corners, vertices);
            } else {
                shape.triangle([corners[0], corners[1], corners[2]], vertices);
                shape.triangle([corners[0], corners[2], corners[3]], vertices);
            }
        }
        Collider::Ball { radius } => {
            let ring = std::array::from_fn::<_, CIRCLE_EDGES, _>(|index| {
                circle_point(index, CIRCLE_EDGES, radius)
            });
            shape.draw_ring(&ring, debug, vertices);
        }
        Collider::Capsule {
            half_height,
            radius,
        } => {
            shape.draw_ring(
                &axial::capsule_outline(half_height, radius),
                debug,
                vertices,
            );
        }
        Collider::Cylinder { .. } => unreachable!("cylinder in a validated 2D scene"),
    }
    if debug && !scene.joints.is_empty() {
        draw_hinges(
            &scene.joints,
            index,
            shape.projection,
            canvas,
            false,
            vertices,
        );
    }
    if debug && !scene.constraints.is_empty() {
        draw_constraints(&scene.constraints, index, &shape, false, vertices);
    }
}

fn projection_2d(canvas: Extent) -> Mat4 {
    let aspect = canvas.width as f32 / canvas.height as f32;
    let height = 4.0 / aspect.min(1.0);
    let width = height * aspect;
    Mat4::from_scale_rotation_translation(
        Vec3::new(1.0 / width, 1.0 / height, 1.0),
        glam::Quat::IDENTITY,
        Vec3::new(0.0, 0.0, 0.5),
    )
}

fn draw_hinges(
    joints: &[PhysicsHinge],
    body: usize,
    projection: Mat4,
    canvas: Extent,
    is_3d: bool,
    vertices: &mut Vec<Vertex>,
) {
    let marker = ColliderDraw {
        projection,
        canvas,
        color: [1.0, 0.68, 0.15, 1.0],
    };
    for joint in joints.iter().filter(|joint| joint.bodies[0] == body) {
        let anchor = Vec3::from_array(joint.local_anchors[0]);
        let cross = if is_3d {
            let axis = Vec3::from_array(joint.axes()[0]);
            let axis = (axis / axis.abs().max_element()).normalize();
            marker.edge(anchor - axis * 0.36, anchor + axis * 0.36, vertices);
            let side = axis.any_orthonormal_vector();
            [side, axis.cross(side)]
        } else {
            [Vec3::X, Vec3::Y]
        };
        for arm in cross {
            marker.edge(anchor - arm * 0.16, anchor + arm * 0.16, vertices);
        }
    }
}

fn draw_constraints(
    constraints: &[PhysicsConstraint],
    body: usize,
    shape: &ColliderDraw,
    is_3d: bool,
    vertices: &mut Vec<Vertex>,
) {
    let mut marker = ColliderDraw {
        projection: shape.projection,
        canvas: shape.canvas,
        color: [0.0; 4],
    };
    for constraint in constraints
        .iter()
        .filter(|constraint| constraint.bodies[0] == body)
    {
        let anchor = Vec3::from_array(constraint.local_anchors[0]);
        let frame = constraint.orientation(0);
        match constraint.motion {
            ConstraintMotion::Fixed => {
                marker.color = [0.93, 0.30, 0.86, 1.0];
                let axes = if is_3d {
                    &[Vec3::X, Vec3::Y, Vec3::Z][..]
                } else {
                    &[Vec3::X, Vec3::Y][..]
                };
                for axis in axes {
                    let arm = frame * *axis * 0.22;
                    marker.edge(anchor - arm, anchor + arm, vertices);
                }
            }
            ConstraintMotion::Slider { limits } => {
                marker.color = [0.13, 0.95, 0.32, 1.0];
                let axis = frame * Vec3::X;
                let [start, end] = limits
                    .unwrap_or([-0.5, 0.5])
                    .map(|offset| anchor + axis * offset);
                marker.edge(start, end, vertices);
                if limits.is_some() {
                    let stop = frame * Vec3::Y * 0.16;
                    for end in [start, end] {
                        marker.edge(end - stop, end + stop, vertices);
                    }
                }
            }
        }
    }
}

pub(super) fn draw_3d(
    scene: &Physics3d,
    index: usize,
    model: Mat4,
    view: materials::View,
    canvas: Extent,
    debug: bool,
    vertices: &mut Vec<Vertex>,
) {
    let body = &scene.bodies[index];
    let color = color(body.color, debug);
    let shape = ColliderDraw {
        projection: view.clip * model,
        canvas,
        color,
    };
    match (body.collider, debug) {
        (Collider::Box { half_extents }, true) => {
            let [x, y, z] = half_extents;
            let bottom = SQUARE.map(|point| Vec3::new(x * point.x, y * point.y, -z));
            let top = bottom.map(|point| Vec3::new(point.x, point.y, z));
            shape.contour(&bottom, vertices);
            shape.contour(&top, vertices);
            for (a, b) in bottom.into_iter().zip(top) {
                shape.edge(a, b, vertices);
            }
        }
        (Collider::Ball { radius }, true) => {
            let ring = std::array::from_fn::<_, SPHERE_EDGES, _>(|index| {
                circle_point(index, SPHERE_EDGES, radius)
            });
            shape.contour(&ring, vertices);
            shape.contour(&ring.map(|p| Vec3::new(p.x, 0.0, p.y)), vertices);
            shape.contour(&ring.map(|p| Vec3::new(0.0, p.x, p.y)), vertices);
        }
        (Collider::Box { half_extents }, false) => {
            let initial = vertices.len();
            geometry::cube(
                view.clip * model * Mat4::from_scale(Vec3::from_array(half_extents)),
                vertices,
            );
            for (face, brightness) in vertices[initial..]
                .chunks_mut(6)
                .zip([0.85, 1.0, 0.68, 0.57, 0.35, 0.46])
            {
                for vertex in face {
                    vertex.color = [
                        color[0] * brightness,
                        color[1] * brightness,
                        color[2] * brightness,
                        1.0,
                    ];
                }
            }
        }
        (Collider::Ball { radius }, false) => {
            materials::ball(
                view,
                model * Mat4::from_scale(Vec3::splat(radius)),
                color,
                vertices,
            );
        }
        (
            Collider::Capsule {
                half_height,
                radius,
            },
            true,
        ) => {
            axial::capsule_wire(&shape, half_height, radius, vertices);
        }
        (
            Collider::Cylinder {
                half_height,
                radius,
            },
            true,
        ) => {
            axial::cylinder_wire(&shape, half_height, radius, vertices);
        }
        (
            Collider::Capsule {
                half_height,
                radius,
            },
            false,
        ) => {
            let surface = materials::Surface::new(view, model, Default::default());
            axial::solid(
                &surface,
                &axial::CAPSULE,
                half_height,
                radius,
                color,
                vertices,
            );
        }
        (
            Collider::Cylinder {
                half_height,
                radius,
            },
            false,
        ) => {
            let surface = materials::Surface::new(view, model, Default::default());
            axial::solid(
                &surface,
                &axial::CYLINDER,
                half_height,
                radius,
                color,
                vertices,
            );
        }
    }
    if debug && !scene.joints.is_empty() {
        draw_hinges(
            &scene.joints,
            index,
            shape.projection,
            canvas,
            true,
            vertices,
        );
    }
    if debug && !scene.constraints.is_empty() {
        draw_constraints(&scene.constraints, index, &shape, true, vertices);
    }
}

fn color(rgb: [f32; 3], debug: bool) -> [f32; 4] {
    let [r, g, b] = if debug {
        rgb.map(|channel| 0.36 + channel * 0.64)
    } else {
        rgb
    };
    [r, g, b, 1.0]
}

fn circle_point(index: usize, segments: usize, radius: f32) -> Vec3 {
    let (sin, cos) = (index as f32 * TAU / segments as f32).sin_cos();
    Vec3::new(radius * cos, radius * sin, 0.0)
}

struct ColliderDraw {
    projection: Mat4,
    canvas: Extent,
    color: [f32; 4],
}

impl ColliderDraw {
    fn draw_ring(&self, ring: &[Vec3], debug: bool, vertices: &mut Vec<Vertex>) {
        if debug {
            self.contour(ring, vertices);
        } else {
            for (index, &point) in ring.iter().enumerate() {
                self.triangle(
                    [Vec3::ZERO, point, ring[(index + 1) % ring.len()]],
                    vertices,
                );
            }
        }
    }

    fn triangle(&self, points: [Vec3; 3], vertices: &mut Vec<Vertex>) {
        vertices.extend(points.map(|point| self.vertex(self.projection * point.extend(1.0))));
    }

    fn contour(&self, points: &[Vec3], vertices: &mut Vec<Vertex>) {
        for (index, &point) in points.iter().enumerate() {
            self.edge(point, points[(index + 1) % points.len()], vertices);
        }
    }

    fn edge(&self, start: Vec3, end: Vec3, vertices: &mut Vec<Vertex>) {
        let Some((a, b)) = clip_edge(
            self.projection * start.extend(1.0),
            self.projection * end.extend(1.0),
        ) else {
            return;
        };
        let scale = Vec2::new(self.canvas.width as f32, self.canvas.height as f32) * 0.5;
        let delta = (b.xy() / b.w - a.xy() / a.w) * scale;
        let normal = Vec2::new(-delta.y, delta.x).normalize_or_zero() / scale;
        if normal == Vec2::ZERO {
            return;
        }
        let offset = Vec4::new(normal.x, normal.y, 0.0, 0.0);
        let points = [
            a + offset * a.w,
            a - offset * a.w,
            b - offset * b.w,
            b + offset * b.w,
        ];
        vertices.extend([0, 1, 2, 0, 2, 3].map(|index| self.vertex(points[index])));
    }

    fn vertex(&self, position: Vec4) -> Vertex {
        Vertex {
            clip_position: position.to_array(),
            color: self.color,
            ..Default::default()
        }
    }
}

fn clip_edge(mut a: Vec4, mut b: Vec4) -> Option<(Vec4, Vec4)> {
    let distance_a = a.w - a.z;
    let distance_b = b.w - b.z;
    match (distance_a < 0.0, distance_b < 0.0) {
        (true, true) => return None,
        (true, false) => a = a.lerp(b, distance_a / (distance_a - distance_b)),
        (false, true) => b = b.lerp(a, distance_b / (distance_b - distance_a)),
        (false, false) => {}
    }
    (a.w > 0.0 && b.w > 0.0).then_some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_edges_keep_the_portion_in_front_of_the_near_plane() {
        let outside = Vec4::new(0.0, 0.0, 0.1, -0.5);
        let inside = Vec4::new(0.25, 0.0, 0.1, 0.5);
        assert!(clip_edge(outside, outside).is_none());
        let (near, end) = clip_edge(outside, inside).unwrap();
        assert!((near.w - near.z).abs() < 1e-6);
        assert_eq!(end, inside);
        let (reverse_start, reverse_end) = clip_edge(inside, outside).unwrap();
        assert_eq!(reverse_start, end);
        assert!(near.abs_diff_eq(reverse_end, 1e-6));
    }
}
