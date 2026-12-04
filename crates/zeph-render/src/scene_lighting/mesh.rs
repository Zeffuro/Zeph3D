use anyhow::{Result, ensure};
use glam::{Mat4, Quat, Vec3};
use zeph_asset::{Mesh, MeshSidedness, MeshUvSets, MeshVertex};
use zeph_rhi::{
    AlphaMode, LightingVertex, MAX_LIGHTING_VERTICES, MaterialDetailVertex, MaterialUvVertex,
    Vertex,
};

use crate::{
    AuthoredMaterial, Project,
    material_detail::{self, DrawTangents},
    material_library::SurfaceMaterial,
    materials::{IndexedSurface, View},
    presenter::{SurfaceKind, SurfaceRange},
};

#[derive(Default)]
pub(crate) struct LightingMesh {
    pub vertices: Vec<Vertex>,
    pub details: Vec<MaterialDetailVertex>,
    pub uvs: Vec<MaterialUvVertex>,
    pub materials: Vec<SurfaceMaterial>,
    pub ranges: Vec<SurfaceRange>,
    pub blend_order: Vec<(usize, f32)>,
    blends: Vec<(usize, BlendDepth)>,
}

pub(crate) struct MaterialPrimitive<'a> {
    pub surface: IndexedSurface<'a>,
    pub material: usize,
    pub first_vertex: u32,
    pub uv_sets: Option<&'a MeshUvSets>,
    pub tangents: Option<&'a [[f32; 4]]>,
    pub sort_posed_faces: bool,
    pub motion_corners: Option<(&'a mut Vec<usize>, usize)>,
}

enum BlendDepth {
    WorldCenter(Vec3),
    PosedFaces(MeshSidedness),
}

pub(crate) fn append_flat(
    surface: IndexedSurface<'_>,
    material: Option<&AuthoredMaterial>,
    transform: impl Fn(MeshVertex) -> (Vec3, Vec3),
    vertices: &mut Vec<LightingVertex>,
) {
    let [r, g, b] = material.map_or([1.0; 3], |value| value.base_color);
    let factors = material.map_or(surface.material, AuthoredMaterial::factors);
    vertices.extend(surface.indices.iter().map(|&index| {
        let vertex = surface.vertices[index as usize];
        let (position, normal) = transform(vertex);
        LightingVertex {
            position: position.to_array(),
            normal: normal.to_array(),
            albedo_metallic: [
                r * vertex.color[0],
                g * vertex.color[1],
                b * vertex.color[2],
                factors.metallic,
            ],
            roughness: factors.roughness,
            emission: 0.0,
        }
    }));
}

struct Placement {
    bottom: Vec3,
    scale: f32,
    rotation: Quat,
    base: Vec3,
}

impl Placement {
    fn fit(mesh: &Mesh) -> Result<Self> {
        let min = Vec3::from_array(mesh.bounds().min);
        let delta = Vec3::from_array(mesh.bounds().max) - min;
        let longest = delta.max_element();
        ensure!(
            longest.is_finite() && longest > 1e-8,
            "lighting mesh must have a finite nonzero bounding extent"
        );
        Ok(Self {
            bottom: min + Vec3::new(delta.x / 2.0, 0.0, delta.z / 2.0),
            scale: 1.95 / longest,
            rotation: Quat::from_rotation_y(0.44),
            base: Vec3::new(0.0, -1.05, -0.70),
        })
    }

    fn position(&self, vertex: MeshVertex) -> Vec3 {
        self.base + self.rotation * ((Vec3::from_array(vertex.position) - self.bottom) * self.scale)
    }

    fn normal(&self, vertex: MeshVertex) -> Vec3 {
        (self.rotation * Vec3::from_array(vertex.normal)).normalize_or_zero()
    }
}

impl LightingMesh {
    pub(super) fn new(
        project: &Project,
        mesh_index: usize,
        legacy: &mut Vec<LightingVertex>,
    ) -> Result<Self> {
        let mesh = &project.meshes[mesh_index];
        let placement = Placement::fit(mesh)?;
        let imported = mesh.imported_materials();
        let mut result = Self::default();
        let mut material_indices = vec![None; imported.map_or(0, |row| row.materials.len())];
        let mut corner = 0;
        for (index, primitive) in mesh.primitives().iter().enumerate() {
            let end = corner + primitive.indices.len();
            let slot = imported.and_then(|data| data.primitive_materials[index].map(usize::from));
            let sided = primitive.sidedness != MeshSidedness::Legacy;
            let material = slot.and_then(|slot| {
                if let Some(index) = material_indices[slot] {
                    let surface: &SurfaceMaterial = &result.materials[index];
                    return (sided || surface.definition.uses_material_pipeline()).then_some(index);
                }
                let imported = &imported.expect("mesh has an imported slot").materials[slot];
                let surface = SurfaceMaterial::imported(imported);
                if !sided && !surface.definition.uses_material_pipeline() {
                    return None;
                }
                let index = result.materials.len();
                result.materials.push(surface);
                material_indices[slot] = Some(index);
                Some(index)
            });
            let material = material.or_else(|| {
                sided.then(|| {
                    let index = result.materials.len();
                    result
                        .materials
                        .push(SurfaceMaterial::constant(primitive.material));
                    index
                })
            });
            if let Some(material) = material {
                let tangents = result.materials[material]
                    .definition
                    .uses_normal_map()
                    .then(|| &project.imported_tangents(mesh_index)[corner..end]);
                result.append(
                    MaterialPrimitive {
                        surface: primitive.into(),
                        material,
                        first_vertex: 0,
                        uv_sets: primitive.uv_sets.as_ref(),
                        tangents,
                        sort_posed_faces: false,
                        motion_corners: None,
                    },
                    Mat4::from_quat(placement.rotation),
                    |vertex| (placement.position(vertex), placement.normal(vertex)),
                );
            } else {
                let definition =
                    slot.map(|slot| &imported.expect("mesh has an imported slot").materials[slot]);
                let [red, green, blue, _] =
                    definition.map_or([1.0; 4], |material| material.base_color);
                let factors = primitive.material;
                let metallic = definition.map_or(factors.metallic, |material| material.metallic);
                let roughness = definition.map_or(factors.roughness, |material| material.roughness);
                legacy.extend(primitive.indices.iter().map(|&index| {
                    let vertex = primitive.vertices[index as usize];
                    LightingVertex {
                        position: placement.position(vertex).to_array(),
                        normal: placement.normal(vertex).to_array(),
                        albedo_metallic: [
                            vertex.color[0] * red,
                            vertex.color[1] * green,
                            vertex.color[2] * blue,
                            metallic,
                        ],
                        roughness,
                        emission: 0.0,
                    }
                }));
            }
            corner = end;
        }
        ensure!(
            legacy.len() + result.vertices.len() <= MAX_LIGHTING_VERTICES,
            "lighting scene exceeds the vertex submission limit"
        );
        Ok(result)
    }

    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.details.clear();
        self.uvs.clear();
        self.ranges.clear();
        self.blends.clear();
        self.blend_order.clear();
    }

    pub(crate) fn append(
        &mut self,
        input: MaterialPrimitive<'_>,
        model: Mat4,
        transform: impl Fn(MeshVertex) -> (Vec3, Vec3),
    ) {
        let MaterialPrimitive {
            surface,
            material,
            first_vertex,
            uv_sets,
            tangents,
            sort_posed_faces,
            motion_corners,
        } = input;
        let sidedness = surface.sidedness;
        let definition = &self.materials[material].definition;
        let start = self.vertices.len();
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for &index in surface.indices {
            let vertex = surface.vertices[index as usize];
            let (position, normal) = transform(vertex);
            min = min.min(position);
            max = max.max(position);
            let [r, g, b] = definition.base_color;
            let color = [r, g, b, definition.opacity];
            self.vertices.push(Vertex {
                clip_position: position.extend(1.0).to_array(),
                color: std::array::from_fn(|channel| color[channel] * vertex.color[channel]),
                uv: vertex.uv,
                normal_roughness: normal.extend(1.0 + definition.roughness).to_array(),
                view_metallic: [
                    f32::from(sidedness as u8),
                    definition.alpha_mode.lighting_code(),
                    0.0,
                    definition.metallic,
                ],
            });
            self.uvs.push(material_detail::coordinates(
                index - first_vertex,
                vertex.uv,
                uv_sets,
            ));
        }
        let end = self.vertices.len();
        let mut motion_corners = motion_corners.map(|(corners, base)| {
            let start = corners.len();
            corners.extend(base..base + surface.indices.len());
            &mut corners[start..]
        });
        material_detail::append(
            &mut self.details,
            start..end,
            model,
            definition,
            tangents.map(|source| DrawTangents {
                source,
                faces: None,
            }),
        );
        if sidedness != MeshSidedness::Legacy {
            let mirrored = model.determinant().is_sign_negative();
            if mirrored || surface.pose_frames.is_some() {
                for (face, indices) in surface.indices.as_chunks::<3>().0.iter().enumerate() {
                    if mirrored ^ surface.face_reflected(indices) {
                        let corner = start + face * 3;
                        self.vertices.swap(corner + 1, corner + 2);
                        self.details.swap(corner + 1, corner + 2);
                        self.uvs.swap(corner + 1, corner + 2);
                        if let Some(corners) = &mut motion_corners {
                            corners.swap(face * 3 + 1, face * 3 + 2);
                        }
                    }
                }
            }
        }
        if definition.alpha_mode == AlphaMode::Blend {
            let depth = if sort_posed_faces {
                BlendDepth::PosedFaces(sidedness)
            } else {
                BlendDepth::WorldCenter(min + (max - min) * 0.5)
            };
            self.blends.push((self.ranges.len(), depth));
        }
        self.ranges.push(SurfaceRange {
            start: start as u32,
            end: end as u32,
            kind: SurfaceKind::Material(material),
            separate_uvs: true,
            indexed_solid: false,
        });
    }

    pub(super) fn casters(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.ranges
            .iter()
            .filter(|range| match range.kind {
                SurfaceKind::Material(index) => {
                    self.materials[index].definition.alpha_mode != AlphaMode::Blend
                }
                SurfaceKind::Particle
                | SurfaceKind::Trail
                | SurfaceKind::Decal(_)
                | SurfaceKind::MeshOutline => false,
                SurfaceKind::Sprite(_) | SurfaceKind::EntitySprite(_) => {
                    unreachable!("HDR solid geometry has no sprite surfaces")
                }
            })
            .flat_map(|range| &self.vertices[range.start as usize..range.end as usize])
            .map(|vertex| Vec3::from_slice(&vertex.clip_position))
    }

    pub(super) fn sort_blends(&mut self, camera: View) {
        self.blend_order.clear();
        self.blend_order
            .extend(self.blends.iter().map(|(index, depth)| {
                let depth = match *depth {
                    BlendDepth::WorldCenter(center) => camera.view_depth.dot(center.extend(1.0)),
                    BlendDepth::PosedFaces(sidedness) => {
                        let range = &self.ranges[*index];
                        posed_depth(
                            camera,
                            &self.vertices[range.start as usize..range.end as usize],
                            sidedness,
                        )
                    }
                };
                (*index, depth)
            }));
        self.sort_transparency();
    }

    pub(crate) fn sort_transparency(&mut self) {
        self.blend_order
            .sort_unstable_by(|(left, near), (right, far)| {
                far.total_cmp(near).then_with(|| left.cmp(right))
            });
    }
}

fn posed_depth(camera: View, vertices: &[Vertex], sidedness: MeshSidedness) -> f32 {
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for triangle in vertices.as_chunks::<3>().0 {
        let points = triangle.map(|vertex| Vec3::from_slice(&vertex.clip_position));
        if sidedness == MeshSidedness::Front && !camera.front_face(points) {
            continue;
        }
        for point in points {
            let depth = camera.view_depth.dot(point.extend(1.0));
            min = min.min(depth);
            max = max.max(depth);
        }
    }
    if min.is_finite() {
        min + (max - min) * 0.5
    } else {
        f32::NEG_INFINITY
    }
}

#[cfg(test)]
mod tests {
    use glam::Mat3;
    use zeph_asset::SkinTangentFrame;

    use crate::ViewStyle;

    use super::*;

    #[test]
    fn posed_reflections_keep_all_corner_streams_aligned_and_cull_for_blend_depth() {
        let mut mesh = LightingMesh::default();
        let mut glass = SurfaceMaterial::constant(Default::default());
        glass.definition.alpha_mode = AlphaMode::Blend;
        mesh.materials.push(glass);
        let positions = [
            [0.0, 0.0, 2.0],
            [-1.0, 0.0, 2.0],
            [0.0, 1.0, 2.0],
            [0.0, 0.0, 8.0],
            [-1.0, 0.0, 8.0],
            [0.0, 1.0, 8.0],
        ];
        let vertices = std::array::from_fn::<_, 6, _>(|index| MeshVertex {
            position: positions[index],
            normal: [0.0, 0.0, 1.0],
            color: [1.0; 4],
            uv: [index as f32 / 10.0, 0.0],
        });
        let frames = [-1.0, -1.0, -1.0, 1.0, -1.0, -1.0].map(|orientation| SkinTangentFrame {
            orientation,
            linear: Mat3::IDENTITY,
        });
        let tangents = [Vec3::X, Vec3::Y, Vec3::NEG_X, Vec3::NEG_Y, Vec3::X, Vec3::Y]
            .map(|vector| vector.extend(-1.0).to_array());
        mesh.append(
            MaterialPrimitive {
                surface: IndexedSurface {
                    vertices: &vertices,
                    indices: &[0, 1, 2, 3, 4, 5],
                    material: Default::default(),
                    sidedness: MeshSidedness::Front,
                    pose_frames: Some(&frames),
                },
                material: 0,
                first_vertex: 0,
                uv_sets: None,
                tangents: Some(&tangents),
                sort_posed_faces: true,
                motion_corners: None,
            },
            Mat4::IDENTITY,
            |vertex| {
                (
                    Vec3::from_array(vertex.position),
                    Vec3::from_array(vertex.normal),
                )
            },
        );
        for (corner, source) in [0, 2, 1, 3, 4, 5].into_iter().enumerate() {
            assert_eq!(mesh.vertices[corner].clip_position[..3], positions[source]);
            assert_eq!(mesh.uvs[corner].normal, vertices[source].uv);
            assert_eq!(mesh.details[corner].tangent, tangents[source]);
        }
        mesh.sort_blends(View {
            clip: Mat4::IDENTITY,
            eye: Vec3::Z,
            view_depth: Vec3::Z.extend(0.0),
            level_back: Vec3::NEG_Z,
            style: ViewStyle::Standard,
            orthographic: true,
        });
        assert_eq!(mesh.blend_order, [(0, 2.0)]);
    }
}
