use glam::{Mat4, Quat, Vec3};
use zeph_rhi::Vertex;

use crate::{geometry, materials::View};

pub(super) fn tracks(view: View, vertices: &mut Vec<Vertex>) {
    let mut draw = |center, size, color| cuboid(view.clip, center, size, color, vertices);
    draw(
        Vec3::new(0.0, -0.07, 0.0),
        Vec3::new(2.26, 0.08, 1.37),
        [0.09, 0.14, 0.23],
    );
    for z in [-0.875, 0.0, 0.875] {
        draw(
            Vec3::new(0.0, 0.06, z),
            Vec3::new(2.17, 0.055, 0.33),
            [0.17, 0.23, 0.31],
        );
        for offset in [-0.27, 0.27] {
            draw(
                Vec3::new(0.0, 0.165, z + offset),
                Vec3::new(2.17, 0.05, 0.026),
                [0.22, 0.40, 0.51],
            );
        }
        for x in [-1.875, -0.9375, 0.0, 0.9375, 1.875] {
            draw(
                Vec3::new(x, 0.126, z),
                Vec3::new(0.025, 0.011, 0.23),
                [0.32, 0.48, 0.55],
            );
        }
    }
}

pub(super) fn shuttle(index: u8, view: View, model: Mat4, vertices: &mut Vec<Vertex>) {
    let body = [[0.12, 0.88, 0.84], [1.0, 0.55, 0.14], [0.90, 0.32, 0.70]][usize::from(index)];
    let clip = view.clip * model;
    cuboid(
        clip,
        Vec3::ZERO,
        Vec3::new(0.255, 0.125, 0.19),
        body,
        vertices,
    );
    cuboid(
        clip,
        Vec3::new(0.0, 0.151, 0.0),
        Vec3::new(0.134, 0.073, 0.138),
        [0.55, 0.73, 0.86],
        vertices,
    );
}

fn cuboid(clip: Mat4, center: Vec3, size: Vec3, color: [f32; 3], vertices: &mut Vec<Vertex>) {
    let start = vertices.len();
    let model = Mat4::from_scale_rotation_translation(size, Quat::IDENTITY, center);
    geometry::cube(clip * model, vertices);
    for (face, brightness) in vertices[start..]
        .as_chunks_mut::<6>()
        .0
        .iter_mut()
        .zip([0.75, 1.0, 0.62, 0.83, 0.55, 0.48])
    {
        let [r, g, b] = color.map(|channel| channel * brightness);
        for vertex in face {
            vertex.color = [r, g, b, 1.0];
        }
    }
}
