use std::{
    f32::consts::{PI, TAU},
    sync::LazyLock,
};

use anyhow::{Result, ensure};
use glam::{Mat3, Mat4, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zeph_asset::{Mesh, MeshMaterial, MeshPrimitive, MeshSidedness, MeshVertex, SkinTangentFrame};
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
    pub view_depth: Vec4,
    pub level_back: Vec3,
    pub style: ViewStyle,
    pub orthographic: bool,
}

impl View {
    pub(super) fn blend_depth(self, position: Vec3) -> f32 {
        let clip = self.clip * position.extend(1.0);
        if self.orthographic { -clip.z } else { clip.w }
    }

    pub(super) fn front_face(self, [a, b, c]: [Vec3; 3]) -> bool {
        let eye = if self.orthographic {
            self.eye
        } else {
            self.eye - a
        };
        (b - a).cross(c - a).dot(eye) > 0.0
    }
}

pub(super) struct Surface {
    view: View,
    model: Mat4,
    normals: Mat3,
    material: MeshMaterial,
}

impl Surface {
    pub(super) fn new(view: View, model: Mat4, material: MeshMaterial) -> Self {
        Self {
            view,
            model,
            normals: Mat3::from_mat4(model).inverse().transpose(),
            material,
        }
    }

    pub(super) fn vertex(
        &self,
        position: Vec3,
        normal: Vec3,
        color: [f32; 4],
        uv: [f32; 2],
    ) -> Vertex {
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

pub(super) fn mesh_normalization(mesh: &Mesh) -> (Vec3, f32) {
    let bounds = mesh.bounds();
    let min = Vec3::from_array(bounds.min);
    let extent = Vec3::from_array(bounds.max) - min;
    let center = min + extent * 0.5;
    let scale = (2.5 / extent.max_element().max(f32::MIN_POSITIVE)).min(1e12);
    (center, scale)
}

pub(super) fn mesh_with_material(
    view: View,
    model: Mat4,
    mesh: &Mesh,
    material: Option<&crate::AuthoredMaterial>,
    vertices: &mut Vec<Vertex>,
) {
    let normalization = mesh_normalization(mesh);
    for primitive in mesh.primitives() {
        mesh_primitive(view, model, primitive, normalization, material, vertices);
    }
}

pub(super) fn mesh_primitive(
    view: View,
    model: Mat4,
    primitive: &MeshPrimitive,
    (center, scale): (Vec3, f32),
    material: Option<&crate::AuthoredMaterial>,
    vertices: &mut Vec<Vertex>,
) {
    let factors = material.map_or(primitive.material, crate::AuthoredMaterial::factors);
    let surface = Surface::new(view, model, factors);
    for &index in &primitive.indices {
        let vertex = primitive.vertices[index as usize];
        let position = (Vec3::from_array(vertex.position) - center) * scale;
        vertices.push(mesh_vertex(&surface, position, vertex, material, false));
    }
}

pub(super) struct SidedMeshView {
    view: View,
    model: Mat4,
    center: Vec3,
    scale: f32,
    local_eye: Vec3,
    normals: Mat3,
}

pub(super) struct IndexedSurface<'a> {
    pub vertices: &'a [MeshVertex],
    pub indices: &'a [u32],
    pub material: MeshMaterial,
    pub sidedness: MeshSidedness,
    pub pose_frames: Option<&'a [SkinTangentFrame]>,
}

impl<'a> From<&'a MeshPrimitive> for IndexedSurface<'a> {
    fn from(primitive: &'a MeshPrimitive) -> Self {
        Self {
            vertices: &primitive.vertices,
            indices: &primitive.indices,
            material: primitive.material,
            sidedness: primitive.sidedness,
            pose_frames: None,
        }
    }
}

impl IndexedSurface<'_> {
    pub(super) fn face_reflected(&self, indices: &[u32; 3]) -> bool {
        // A skin fold can mix orientations across a face. Uniform reflection reverses it.
        self.pose_frames.is_some_and(|frames| {
            indices
                .iter()
                .all(|&index| frames[index as usize].orientation < 0.0)
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct RetainedFace {
    pub corner: usize,
    pub back: bool,
}

impl SidedMeshView {
    pub(super) fn new(view: View, model: Mat4, (center, scale): (Vec3, f32)) -> Self {
        let direction_or_position = if view.orthographic {
            view.eye
        } else {
            view.eye - model.w_axis.truncate()
        };
        let inverse = Mat3::from_mat4(model).inverse();
        let local_eye = inverse * direction_or_position;
        Self {
            view,
            model,
            center,
            scale,
            local_eye,
            normals: inverse.transpose(),
        }
    }

    pub(super) fn append(
        &self,
        primitive: IndexedSurface<'_>,
        material: Option<&crate::AuthoredMaterial>,
        mut retained: Option<&mut Vec<RetainedFace>>,
        output: &mut Vec<Vertex>,
    ) {
        let factors = material.map_or(primitive.material, crate::AuthoredMaterial::factors);
        let surface = Surface {
            view: self.view,
            model: self.model,
            normals: self.normals,
            material: factors,
        };
        for (face, indices) in primitive.indices.as_chunks::<3>().0.iter().enumerate() {
            let vertices = indices.map(|index| primitive.vertices[index as usize]);
            let points = vertices
                .map(|vertex| (Vec3::from_array(vertex.position) - self.center) * self.scale);
            let [a, b, c] = points;
            let to_eye = if self.view.orthographic {
                self.local_eye
            } else {
                self.local_eye - a
            };
            // Local winding makes the test invariant under a mirrored instance transform.
            let back = if primitive.sidedness == MeshSidedness::Legacy {
                false
            } else {
                ((b - a).cross(c - a).dot(to_eye) < 0.0) ^ primitive.face_reflected(indices)
            };
            if back && primitive.sidedness == MeshSidedness::Front {
                continue;
            }
            if let Some(faces) = retained.as_deref_mut() {
                faces.push(RetainedFace {
                    corner: face * 3,
                    back,
                });
            }
            for (position, vertex) in points.into_iter().zip(vertices) {
                output.push(mesh_vertex(&surface, position, vertex, material, back));
            }
        }
    }
}

fn mesh_vertex(
    surface: &Surface,
    position: Vec3,
    vertex: MeshVertex,
    material: Option<&crate::AuthoredMaterial>,
    reverse_normal: bool,
) -> Vertex {
    let mut color = vertex.color;
    if let Some(material) = material {
        for (channel, factor) in color.iter_mut().zip(material.base_color) {
            *channel *= factor;
        }
        color[3] = if surface.view.style == ViewStyle::Standard
            && material.alpha_mode != zeph_rhi::AlphaMode::Opaque
        {
            color[3] * material.opacity
        } else {
            1.0
        };
    }
    let mut normal = Vec3::from_array(vertex.normal);
    if reverse_normal {
        normal = -normal;
    }
    surface.vertex(position, normal, color, vertex.uv)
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
    fn uniformly_reflected_skin_keeps_the_logical_front_face() {
        let vertices = [[0.0; 3], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]].map(|position| MeshVertex {
            position,
            normal: [0.0, 0.0, -1.0],
            color: [1.0; 4],
            uv: [0.0; 2],
        });
        let pose = [SkinTangentFrame {
            linear: -Mat3::IDENTITY,
            orientation: -1.0,
        }; 3];
        for (eye, side, expected) in [
            (Vec3::Z, MeshSidedness::Front, None),
            (Vec3::NEG_Z, MeshSidedness::Front, Some(-1.0)),
            (Vec3::Z, MeshSidedness::Double, Some(1.0)),
            (Vec3::NEG_Z, MeshSidedness::Double, Some(-1.0)),
        ] {
            let view = View {
                clip: Mat4::IDENTITY,
                eye,
                view_depth: (-eye).extend(0.0),
                level_back: eye,
                style: ViewStyle::Standard,
                orthographic: true,
            };
            let mut output = Vec::new();
            SidedMeshView::new(view, Mat4::IDENTITY, (Vec3::ZERO, 1.0)).append(
                IndexedSurface {
                    vertices: &vertices,
                    indices: &[0, 1, 2],
                    material: Default::default(),
                    sidedness: side,
                    pose_frames: Some(&pose),
                },
                None,
                None,
                &mut output,
            );
            assert_eq!(
                output.first().map(|vertex| vertex.normal_roughness[2]),
                expected
            );
        }
    }

    #[test]
    fn sided_triangles_crossing_the_camera_plane_use_local_winding() {
        let eye = Vec3::new(0.0, 0.0, 0.2);
        let perspective = View {
            clip: Mat4::perspective_infinite_reverse_rh(0.8, 1.0, 0.04)
                * Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y),
            eye,
            view_depth: Vec4::ZERO,
            level_back: Vec3::Z,
            style: ViewStyle::Standard,
            orthographic: false,
        };
        let mut primitive = MeshPrimitive {
            vertices: [[-0.1, -0.1, 0.0], [0.1, -0.1, 0.0], [0.0, 0.1, 0.25]]
                .map(|position| MeshVertex {
                    position,
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0; 2],
                    color: [1.0; 4],
                })
                .to_vec(),
            indices: vec![0, 1, 2, 0, 2, 1],
            material: Default::default(),
            sidedness: MeshSidedness::Front,
            uv_sets: None,
        };
        let mut output = Vec::new();
        let mut retained = Vec::new();
        for (orthographic, model) in [
            (false, Mat4::IDENTITY),
            (false, Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0))),
            (true, Mat4::IDENTITY),
        ] {
            let view = SidedMeshView::new(
                View {
                    orthographic,
                    ..perspective
                },
                model,
                (Vec3::ZERO, 1.0),
            );
            primitive.sidedness = MeshSidedness::Front;
            view.append((&primitive).into(), None, Some(&mut retained), &mut output);
            assert_eq!(output.len(), 3);
            assert!(output[2].clip_position[3] < 0.0);
            assert_eq!(retained[0].corner, 0);
            assert!(!retained[0].back);
            output.clear();
            retained.clear();
            primitive.sidedness = MeshSidedness::Double;
            view.append((&primitive).into(), None, Some(&mut retained), &mut output);
            assert_eq!(output.len(), 6);
            assert_eq!(retained[1].corner, 3);
            assert!(retained[1].back);
            assert_eq!(output[4].normal_roughness[2], -1.0);
            output.clear();
            retained.clear();
        }
    }

    #[test]
    fn normals_follow_the_inverse_transpose_in_world_space() {
        let model = Mat4::from_scale(Vec3::new(4.0, 1.0, 2.0));
        let surface = Surface::new(
            View {
                clip: Mat4::IDENTITY,
                eye: 3.0 * Vec3::Z,
                view_depth: Vec4::ZERO,
                level_back: Vec3::Z,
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
