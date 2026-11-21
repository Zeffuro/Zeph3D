use glam::{Mat4, Quat, Vec3};
use zeph_rhi::Vertex;

use crate::{geometry, materials};

pub(super) fn deck(view: materials::View, vertices: &mut Vec<Vertex>) {
    let mut draw = |center, size, rotation, color| {
        let start = vertices.len();
        let model = Mat4::from_scale_rotation_translation(size, rotation, center);
        geometry::cube(view.clip * model, vertices);
        for vertex in &mut vertices[start..] {
            vertex.color = color;
        }
    };
    draw(
        Vec3::new(0.0, -0.15, 0.0),
        Vec3::new(1.70, 0.10, 1.18),
        Quat::IDENTITY,
        [0.072, 0.128, 0.210, 1.0],
    );
    for index in 0..12 {
        let angle = index as f32 * std::f32::consts::TAU / 12.0;
        let (sin, cos) = angle.sin_cos();
        draw(
            Vec3::new(1.35 * cos, -0.045, 0.90 * sin),
            Vec3::new(0.12, 0.008, 0.022),
            Quat::from_rotation_y((-0.90 * cos).atan2(-1.35 * sin)),
            [0.18, 0.40, 0.53, 1.0],
        );
    }
}

pub(super) fn actor(index: u8, view: materials::View, model: Mat4, vertices: &mut Vec<Vertex>) {
    let colors = [
        [0.07, 0.79, 0.92, 1.0],
        [1.0, 0.48, 0.09, 1.0],
        [0.86, 0.24, 0.72, 1.0],
    ];
    materials::ball(view, model, colors[usize::from(index)], vertices);
}
