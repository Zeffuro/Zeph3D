use glam::{Mat4, Vec3};
use zeph_rhi::{Extent, Vertex};

pub(super) const QUAD_VERTICES: usize = 6;
pub(super) const CUBE_VERTICES: usize = 6 * QUAD_VERTICES;

pub(super) fn triangle(extent: Extent, vertices: &mut Vec<Vertex>) {
    if !extent.has_area() {
        return;
    }
    let aspect = extent.width as f32 / extent.height as f32;
    let x = 0.68 / aspect.max(1.0);
    let y = 0.64 * aspect.min(1.0);
    vertices.extend([
        Vertex {
            clip_position: [0.0, y, 0.5, 1.0],
            color: [0.05, 0.80, 0.93, 1.0],
            ..Default::default()
        },
        Vertex {
            clip_position: [-x, -y, 0.5, 1.0],
            color: [0.98, 0.18, 0.14, 1.0],
            ..Default::default()
        },
        Vertex {
            clip_position: [x, -y, 0.5, 1.0],
            color: [0.25, 0.08, 0.98, 1.0],
            ..Default::default()
        },
    ]);
}

pub(super) fn cube(project: Mat4, vertices: &mut Vec<Vertex>) {
    let corners = [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ]
    .map(|point| (project * Vec3::from_array(point).extend(1.0)).to_array());
    let faces = [
        ([4, 5, 6, 7], [0.08, 0.61, 0.74, 1.0]),
        ([3, 7, 6, 2], [0.66, 0.84, 0.95, 1.0]),
        ([0, 4, 7, 3], [0.11, 0.23, 0.64, 1.0]),
        ([5, 1, 2, 6], [0.78, 0.31, 0.11, 1.0]),
        ([1, 0, 3, 2], [0.13, 0.36, 0.41, 1.0]),
        ([0, 1, 5, 4], [0.36, 0.13, 0.53, 1.0]),
    ];
    for (corners_of_face, color) in faces {
        for index in [0, 1, 2, 0, 2, 3] {
            vertices.push(Vertex {
                clip_position: corners[corners_of_face[index]],
                color,
                ..Default::default()
            });
        }
    }
}

pub(super) fn quad(project: Mat4, vertices: &mut Vec<Vertex>) {
    let corners = [
        (Vec3::new(-1.0, 1.0, 0.0), [0.0, 0.0]),
        (Vec3::new(-1.0, -1.0, 0.0), [0.0, 1.0]),
        (Vec3::new(1.0, -1.0, 0.0), [1.0, 1.0]),
        (Vec3::new(1.0, 1.0, 0.0), [1.0, 0.0]),
    ]
    .map(|(position, uv)| ((project * position.extend(1.0)).to_array(), uv));
    append_textured_quad(corners, vertices);
}

pub(super) fn append_textured_quad(corners: [([f32; 4], [f32; 2]); 4], vertices: &mut Vec<Vertex>) {
    let order: [usize; QUAD_VERTICES] = [0, 1, 2, 0, 2, 3];
    vertices.extend(order.map(|index| {
        let (clip_position, uv) = corners[index];
        Vertex {
            clip_position,
            color: [1.0; 4],
            uv,
            ..Default::default()
        }
    }));
}
