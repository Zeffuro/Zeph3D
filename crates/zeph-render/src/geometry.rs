use glam::{Mat3, Mat4, Vec3};
use zeph_rhi::{Extent, LightingVertex, Vertex};

pub(super) const QUAD_VERTICES: usize = 6;
pub(super) const CUBE_VERTICES: usize = 6 * QUAD_VERTICES;
pub(super) const CUBE_CORNERS: [[f32; 3]; 8] = [
    [-1.0, -1.0, -1.0],
    [1.0, -1.0, -1.0],
    [1.0, 1.0, -1.0],
    [-1.0, 1.0, -1.0],
    [-1.0, -1.0, 1.0],
    [1.0, -1.0, 1.0],
    [1.0, 1.0, 1.0],
    [-1.0, 1.0, 1.0],
];
pub(super) const CUBE_FACES: [[usize; 4]; 6] = [
    [4, 5, 6, 7],
    [3, 7, 6, 2],
    [0, 4, 7, 3],
    [5, 1, 2, 6],
    [1, 0, 3, 2],
    [0, 1, 5, 4],
];
const CUBE_COLORS: [[f32; 4]; 6] = [
    [0.08, 0.61, 0.74, 1.0],
    [0.66, 0.84, 0.95, 1.0],
    [0.11, 0.23, 0.64, 1.0],
    [0.78, 0.31, 0.11, 1.0],
    [0.13, 0.36, 0.41, 1.0],
    [0.36, 0.13, 0.53, 1.0],
];
pub(super) const QUAD_INDICES: [usize; 6] = [0, 1, 2, 0, 2, 3];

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
    cube_with_colors(project, &CUBE_COLORS, vertices);
}

pub(super) fn cube_with_colors(project: Mat4, colors: &[[f32; 4]; 6], vertices: &mut Vec<Vertex>) {
    let corners =
        CUBE_CORNERS.map(|point| (project * Vec3::from_array(point).extend(1.0)).to_array());
    for (corners_of_face, &color) in CUBE_FACES.into_iter().zip(colors) {
        for index in QUAD_INDICES {
            vertices.push(Vertex {
                clip_position: corners[corners_of_face[index]],
                color,
                ..Default::default()
            });
        }
    }
}

pub(super) fn lit_cube(model: Mat4, vertices: &mut Vec<LightingVertex>) {
    lit_cube_with_colors(model, &CUBE_COLORS, vertices);
}

pub(super) fn lit_cube_with_colors(
    model: Mat4,
    colors: &[[f32; 4]; 6],
    vertices: &mut Vec<LightingVertex>,
) {
    let corners = CUBE_CORNERS.map(|point| model.transform_point3(Vec3::from_array(point)));
    let normals = Mat3::from_mat4(model).inverse().transpose();
    let local_normals = [
        Vec3::Z,
        Vec3::Y,
        Vec3::NEG_X,
        Vec3::X,
        Vec3::NEG_Z,
        Vec3::NEG_Y,
    ];
    for ((face, &[r, g, b, _]), local) in CUBE_FACES.into_iter().zip(colors).zip(local_normals) {
        let normal = (normals * local).normalize_or_zero().to_array();
        vertices.extend(QUAD_INDICES.map(|index| LightingVertex {
            position: corners[face[index]].to_array(),
            normal,
            albedo_metallic: [r, g, b, 0.0],
            roughness: 0.72,
            emission: 0.0,
        }));
    }
}

pub(super) const fn face_shades([r, g, b]: [f32; 3]) -> [[f32; 4]; 6] {
    let factors = [0.62, 1.0, 0.46, 0.75, 0.55, 0.4];
    let mut colors = [[0.0; 4]; 6];
    let mut index = 0;
    while index < colors.len() {
        let factor = factors[index];
        colors[index] = [r * factor, g * factor, b * factor, 1.0];
        index += 1;
    }
    colors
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
