use std::{collections::HashMap, ops::Range, sync::OnceLock};

use glam::{DVec3, Mat3, Mat4, Vec3};
use zeph_asset::{Mesh, MeshPrimitive, MeshUvSets, MeshVertex};
use zeph_rhi::{MaterialDetailVertex, MaterialUvVertex};

use crate::{AuthoredMaterial, Project, materials::RetainedFace};

#[derive(Debug, Default)]
pub(super) struct MeshGeometryCache {
    primary: OnceLock<Vec<[f32; 4]>>,
    imported: OnceLock<Vec<[f32; 4]>>,
    pub(super) vertices_without_normal_maps: OnceLock<usize>,
    pub(super) vertices_with_primary_normal_map: OnceLock<usize>,
    pub(super) vertices_with_imported_normal_maps: OnceLock<usize>,
}

pub(super) struct DrawTangents<'a> {
    pub source: &'a [[f32; 4]],
    pub faces: Option<&'a [RetainedFace]>,
}

impl Project {
    pub(super) fn tangents(&self, mesh: usize) -> &[[f32; 4]] {
        self.mesh_geometry[mesh]
            .primary
            .get_or_init(|| build_tangents(&self.meshes[mesh], false))
    }

    pub(super) fn imported_tangents(&self, mesh: usize) -> &[[f32; 4]] {
        let geometry = &self.meshes[mesh];
        if geometry.has_separate_uvs() {
            self.mesh_geometry[mesh]
                .imported
                .get_or_init(|| build_tangents(geometry, true))
        } else {
            self.tangents(mesh)
        }
    }
}

pub(super) fn coordinates(
    index: u32,
    primary: [f32; 2],
    sets: Option<&MeshUvSets>,
) -> MaterialUvVertex {
    let coordinate = |role| {
        sets.map_or(primary, |sets| {
            sets.coordinate(primary, index as usize, role)
        })
    };
    MaterialUvVertex {
        metallic_roughness: coordinate(1),
        normal: coordinate(2),
        occlusion: coordinate(3),
        emissive: coordinate(4),
    }
}

pub(super) fn append(
    stream: &mut Vec<MaterialDetailVertex>,
    range: Range<usize>,
    model: Mat4,
    material: &AuthoredMaterial,
    tangents: Option<DrawTangents<'_>>,
) {
    stream.resize(range.start, MaterialDetailVertex::default());
    let [red, green, blue] = material.emissive;
    let mut detail = MaterialDetailVertex {
        emissive_occlusion: [red, green, blue, material.occlusion_strength],
        alpha_cutoff: material.alpha_cutoff,
        ..Default::default()
    };
    if let Some(tangents) = tangents {
        let linear = Mat3::from_mat4(model);
        let mirror = linear.determinant().signum();
        detail.normal_scale = material.normal_scale;
        let convert = |[x, y, z, hand]: [f32; 4], back: bool| {
            let tangent = (linear * Vec3::new(x, y, z)).normalize_or_zero();
            let basis = tangent.extend(hand * mirror);
            MaterialDetailVertex {
                tangent: if back { -basis } else { basis }.to_array(),
                ..detail
            }
        };
        if let Some(faces) = tangents.faces {
            debug_assert_eq!(range.len(), faces.len() * 3);
            for face in faces {
                stream.extend(
                    tangents.source[face.corner..face.corner + 3]
                        .iter()
                        .map(|&corner| convert(corner, face.back)),
                );
            }
        } else {
            debug_assert_eq!(range.len(), tangents.source.len());
            stream.extend(tangents.source.iter().map(|&corner| convert(corner, false)));
        }
    } else {
        stream.resize(range.end, detail);
    }
}

pub(super) fn build_tangents(mesh: &Mesh, imported: bool) -> Vec<[f32; 4]> {
    let count = mesh
        .primitives()
        .iter()
        .map(|primitive| primitive.indices.len())
        .sum();
    let mut directions = Vec::with_capacity(count);
    for (index, primitive) in mesh.primitives().iter().enumerate() {
        let normal_uses_primary = primitive
            .uv_sets
            .as_ref()
            .is_none_or(|sets| sets.bindings[2] == 0);
        if let Some(tangents) = mesh
            .authored_tangents(index)
            .filter(|_| imported || normal_uses_primary)
        {
            directions.extend(
                primitive
                    .indices
                    .iter()
                    .map(|&index| tangents[index as usize]),
            );
            continue;
        }
        let uv_sets = primitive.uv_sets.as_ref().filter(|_| imported);
        append_tangents(primitive, uv_sets, &mut directions);
    }
    directions
}

#[derive(Clone, Copy)]
struct Corner {
    tangent: DVec3,
    normal: DVec3,
    sign: bool,
}

fn append_tangents(
    primitive: &MeshPrimitive,
    uv_sets: Option<&MeshUvSets>,
    output: &mut Vec<[f32; 4]>,
) {
    append_indexed_tangents(
        &primitive.indices,
        |index| primitive.vertices[index as usize],
        |index, primary| {
            uv_sets.map_or(primary, |sets| sets.coordinate(primary, index as usize, 2))
        },
        output,
    );
}

pub(super) fn append_indexed_tangents(
    indices: &[u32],
    vertex: impl Fn(u32) -> MeshVertex,
    normal_uv: impl Fn(u32, [f32; 2]) -> [f32; 2],
    output: &mut Vec<[f32; 4]>,
) {
    let mut sums = HashMap::<(u32, bool), DVec3>::new();
    let mut corners = Vec::with_capacity(indices.len());
    for &indices in indices.as_chunks::<3>().0 {
        let vertices = indices.map(&vertex);
        let positions = vertices.map(|vertex| DVec3::from_array(vertex.position.map(f64::from)));
        let uvs = std::array::from_fn(|corner| normal_uv(indices[corner], vertices[corner].uv));
        let axes = face_axes(uvs, positions);
        for (corner, &index) in indices.iter().enumerate() {
            let normal =
                DVec3::from_array(vertices[corner].normal.map(f64::from)).normalize_or_zero();
            let basis = axes.and_then(|(tangent, bitangent)| {
                let tangent = perpendicular(tangent, normal);
                let orientation = normal.cross(tangent).dot(bitangent);
                (orientation.abs() > 1e-10).then_some(Corner {
                    normal,
                    tangent,
                    sign: orientation.is_sign_positive(),
                })
            });
            if let Some(basis) = basis {
                let left = (positions[(corner + 1) % 3] - positions[corner]).normalize();
                let right = (positions[(corner + 2) % 3] - positions[corner]).normalize();
                let angle = left.dot(right).clamp(-1.0, 1.0).acos();
                // A shared index can sit on both sides of a mirrored UV seam.
                *sums.entry((index, basis.sign)).or_default() += basis.tangent * angle;
            }
            corners.push(basis);
        }
    }
    for (&index, corner) in indices.iter().zip(corners) {
        let Some(corner) = corner else {
            output.push([0.0; 4]);
            continue;
        };
        let smoothed = perpendicular(sums[&(index, corner.sign)], corner.normal);
        let chosen = if smoothed.dot(corner.tangent) > 0.0 {
            smoothed
        } else {
            corner.tangent
        };
        let sign = if corner.sign { 1.0 } else { -1.0 };
        output.push(chosen.as_vec3().extend(sign).to_array());
    }
}

fn perpendicular(vector: DVec3, normal: DVec3) -> DVec3 {
    (vector - normal * normal.dot(vector)).normalize_or_zero()
}

fn face_axes(uvs: [[f32; 2]; 3], points: [DVec3; 3]) -> Option<(DVec3, DVec3)> {
    let [a, b, c] = points;
    let first = b - a;
    let second = c - a;
    if first.cross(second).length_squared() == 0.0 {
        return None;
    }
    let [origin, left, right] = uvs.map(|uv| glam::DVec2::from_array(uv.map(f64::from)));
    let u = left - origin;
    let v = right - origin;
    let determinant = u.perp_dot(v);
    if determinant.abs() <= 16.0 * f64::EPSILON * u.length() * v.length() {
        return None;
    }
    let sign = determinant.signum();
    Some((
        ((first * v.y - second * u.y) * sign).normalize(),
        ((second * u.x - first * v.x) * sign).normalize(),
    ))
}

#[cfg(test)]
mod tests {
    use zeph_asset::MeshVertex;

    use super::*;

    fn quad(uvs: [[f32; 2]; 4]) -> MeshPrimitive {
        MeshPrimitive {
            vertices: [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]]
                .into_iter()
                .zip(uvs)
                .map(|(position, uv)| MeshVertex {
                    position,
                    uv,
                    normal: [0., 0., 1.],
                    color: [1.; 4],
                })
                .collect(),
            indices: vec![0, 1, 2, 0, 2, 3],
            material: Default::default(),
            sidedness: Default::default(),
            uv_sets: None,
        }
    }

    #[test]
    fn shared_indices_keep_opposite_uv_handedness_and_degenerate_uvs_fall_back() {
        let mut tangents = Vec::new();
        append_tangents(
            &quad([[0., 0.], [1., 0.], [1., 1.], [2., 0.]]),
            None,
            &mut tangents,
        );
        assert_eq!(&tangents[..3], &[[1., 0., 0., 1.]; 3]);
        for tangent in &tangents[3..] {
            assert_eq!(tangent[3], -1.0);
            assert!((Vec3::from_slice(tangent).length() - 1.0).abs() < 1e-6);
            assert_eq!(tangent[2], 0.0);
        }
        tangents.clear();
        append_tangents(&quad([[0.; 2]; 4]), None, &mut tangents);
        assert_eq!(tangents, [[0.; 4]; 6]);
    }

    #[test]
    fn normal_map_tangents_use_their_own_rotated_and_mirrored_coordinates() {
        let primitive = quad([[0., 0.], [1., 0.], [1., 1.], [0., 1.]]);
        let sets = MeshUvSets {
            bindings: [0, 0, 1, 0, 0],
            additional: vec![vec![[0., 0.], [0., 1.], [1., 1.], [1., 0.]]],
        };
        let mut primary = Vec::new();
        let mut imported = Vec::new();
        append_tangents(&primitive, None, &mut primary);
        append_tangents(&primitive, Some(&sets), &mut imported);
        assert_eq!(primary, [[1., 0., 0., 1.]; 6]);
        assert_eq!(imported, [[0., 1., 0., -1.]; 6]);
    }

    #[test]
    fn authored_tangents_follow_their_normal_map_coordinates() -> anyhow::Result<()> {
        let uvs = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        let mut separate = quad(uvs);
        separate.uv_sets = Some(MeshUvSets {
            bindings: [0, 0, 1, 0, 0],
            additional: vec![vec![[0., 0.], [0., 1.], [1., 1.], [1., 0.]]],
        });
        let primary = quad(uvs);
        let generated = quad(uvs);
        let authored = [0., -1., 0., 1.];
        let mesh = Mesh::new(vec![separate, primary, generated])?.with_authored_tangents(vec![
            Some(vec![authored; 4]),
            Some(vec![authored; 4]),
            None,
        ])?;
        assert_eq!(
            build_tangents(&mesh, false),
            [[1., 0., 0., 1.]; 6]
                .into_iter()
                .chain([authored; 6])
                .chain([[1., 0., 0., 1.]; 6])
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            build_tangents(&mesh, true),
            [authored; 12]
                .into_iter()
                .chain([[1., 0., 0., 1.]; 6])
                .collect::<Vec<_>>(),
        );
        Ok(())
    }
}
