use std::{
    f32::consts::{PI, TAU},
    sync::LazyLock,
};

use anyhow::{Result, ensure};
use glam::{Mat3, Mat4, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::{Mesh, MeshMaterial, MeshVertex};
use zeph_rhi::{MAX_VERTICES, Vertex};

use crate::ViewStyle;

const RINGS: u32 = 10;
const SLICES: u32 = 20;
pub(super) const SPHERE_VERTICES: usize = ((RINGS - 1) * SLICES * 6) as usize;
pub(super) static SPHERE: LazyLock<Vec<Vec3>> = LazyLock::new(|| {
    let mut vertices = Vec::with_capacity(SPHERE_VERTICES);
    for row in 0..RINGS {
        for column in 0..SLICES {
            let a = sphere_point(row, column);
            let b = sphere_point(row, column + 1);
            let c = sphere_point(row + 1, column + 1);
            let d = sphere_point(row + 1, column);
            if row > 0 {
                vertices.extend([a, b, c]);
            }
            if row + 1 < RINGS {
                vertices.extend([a, c, d]);
            }
        }
    }
    vertices
});

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MaterialSphere {
    pub position: [f32; 3],
    pub radius: f32,
    albedo: [f32; 3],
    metallic: f32,
    roughness: f32,
}

pub(super) fn validate_spheres(spheres: &[MaterialSphere]) -> Result<()> {
    ensure!(
        (1..=MAX_VERTICES / SPHERE_VERTICES).contains(&spheres.len()),
        "material sphere count exceeds the supported range"
    );
    for sphere in spheres {
        ensure!(
            sphere
                .position
                .iter()
                .all(|position| position.abs() <= 100.0)
                && (0.001..=100.0).contains(&sphere.radius),
            "sphere position or radius outside the supported range"
        );
        ensure!(
            sphere
                .albedo
                .iter()
                .all(|value| (0.0..=1.0).contains(value)),
            "sphere albedo must be in 0..=1"
        );
        sphere.material().validate()?;
    }
    Ok(())
}

impl MaterialSphere {
    fn material(&self) -> MeshMaterial {
        MeshMaterial {
            metallic: self.metallic,
            roughness: self.roughness,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct View {
    pub clip: Mat4,
    pub eye: Vec3,
    pub style: ViewStyle,
    pub orthographic: bool,
}

struct Surface {
    view: View,
    model: Mat4,
    normals: Mat3,
    material: MeshMaterial,
}

impl Surface {
    fn new(view: View, model: Mat4, material: MeshMaterial) -> Self {
        Self {
            view,
            model,
            normals: Mat3::from_mat4(model).inverse().transpose(),
            material,
        }
    }

    fn vertex(&self, position: Vec3, normal: Vec3, color: [f32; 4], uv: [f32; 2]) -> Vertex {
        let world_position = self.model.transform_point3(position);
        let normal = (self.normals * normal).normalize_or_zero();
        let mode = match self.view.style {
            ViewStyle::Standard => 1.0 + self.material.roughness,
            ViewStyle::WorldNormals => -1.0,
        };
        let direction_to_eye = if self.view.orthographic {
            self.view.eye
        } else {
            self.view.eye - world_position
        };
        Vertex {
            clip_position: (self.view.clip * world_position.extend(1.0)).to_array(),
            color,
            uv,
            normal_roughness: normal.extend(mode).to_array(),
            view_metallic: direction_to_eye.extend(self.material.metallic).to_array(),
        }
    }
}

pub(super) fn mesh(view: View, model: Mat4, mesh: &Mesh, vertices: &mut Vec<Vertex>) {
    let bounds = mesh.bounds();
    let min = Vec3::from_array(bounds.min);
    let extent = Vec3::from_array(bounds.max) - min;
    let center = min + extent * 0.5;
    let scale = (2.5 / extent.max_element().max(f32::MIN_POSITIVE)).min(1e12);
    for primitive in mesh.primitives() {
        let surface = Surface::new(view, model, primitive.material);
        for &index in &primitive.indices {
            let vertex = primitive.vertices[index as usize];
            let position = (Vec3::from_array(vertex.position) - center) * scale;
            vertices.push(surface.vertex(
                position,
                Vec3::from_array(vertex.normal),
                vertex.color,
                vertex.uv,
            ));
        }
    }
}

pub(super) fn deformed_mesh(
    view: View,
    model: Mat4,
    deformed: &[MeshVertex],
    indices: &[u32],
    material: MeshMaterial,
    vertices: &mut Vec<Vertex>,
) {
    let surface = Surface::new(view, model, material);
    vertices.extend(indices.iter().map(|&index| {
        let vertex = deformed[index as usize];
        surface.vertex(
            Vec3::from_array(vertex.position),
            Vec3::from_array(vertex.normal),
            vertex.color,
            vertex.uv,
        )
    }));
}

pub(super) fn sphere(view: View, model: Mat4, sphere: &MaterialSphere, vertices: &mut Vec<Vertex>) {
    let surface = Surface::new(view, model, sphere.material());
    let color = Vec3::from_array(sphere.albedo).extend(1.0).to_array();
    vertices.extend(
        SPHERE
            .iter()
            .map(|&point| surface.vertex(point, point, color, [0.0; 2])),
    );
}

pub(super) fn ball(view: View, model: Mat4, color: [f32; 4], vertices: &mut Vec<Vertex>) {
    let surface = Surface::new(view, model, MeshMaterial::default());
    vertices.extend(
        SPHERE
            .iter()
            .map(|&point| surface.vertex(point, point, color, [0.0; 2])),
    );
}

fn sphere_point(row: u32, column: u32) -> Vec3 {
    match row {
        0 => Vec3::Y,
        RINGS => Vec3::NEG_Y,
        _ => {
            let (sin_theta, cos_theta) = (row as f32 * (PI / RINGS as f32)).sin_cos();
            let (sin_phi, cos_phi) = ((column % SLICES) as f32 * (TAU / SLICES as f32)).sin_cos();
            Vec3::new(sin_theta * cos_phi, cos_theta, sin_theta * sin_phi)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normals_follow_the_inverse_transpose_in_world_space() {
        let model = Mat4::from_scale(Vec3::new(4.0, 1.0, 2.0));
        let surface = Surface::new(
            View {
                clip: Mat4::IDENTITY,
                eye: 3.0 * Vec3::Z,
                style: ViewStyle::WorldNormals,
                orthographic: false,
            },
            model,
            MeshMaterial::default(),
        );
        let vertex = surface.vertex(
            Vec3::X,
            Vec3::new(1.0, 1.0, 0.0).normalize(),
            [1.0; 4],
            [0.0; 2],
        );
        let normal = Vec3::from_slice(&vertex.normal_roughness);
        assert!(normal.abs_diff_eq(Vec3::new(1.0, 4.0, 0.0).normalize(), 1e-6));
        assert_eq!(vertex.normal_roughness[3], -1.0);
        assert_eq!(vertex.view_metallic, [-4.0, 0.0, 3.0, 0.0]);
    }

    #[test]
    fn sphere_triangles_have_outward_normals_and_no_degenerate_poles() {
        assert_eq!(SPHERE.len(), SPHERE_VERTICES);
        for [a, b, c] in SPHERE.as_chunks::<3>().0 {
            assert!((*b - *a).cross(*c - *a).dot(*a) > 0.0);
        }
    }
}
