use anyhow::{Context, Result, ensure};
use glam::{Vec3, Vec4};
use gltf::{Semantic, mesh::Mode};
use zeph_asset::{
    MAX_FILE_BYTES, MeshMaterial, MeshSidedness, MeshVertex, SkinPrimitive, SkinVertex,
};

use super::reserve_bytes;
use crate::{
    gltf_material::{MaterialCooker, PrimitiveMaterial},
    gltf_uv::UvSelection,
    preflight::{self, AccessorKind},
};

pub struct Geometry {
    pub vertices: Vec<SkinVertex>,
    pub indices: Vec<u32>,
    pub material: MeshMaterial,
    pub surfaces: Option<PrimitiveSurfaces>,
}

pub struct PrimitiveSurfaces {
    pub primitives: Vec<SkinPrimitive>,
    pub slots: Vec<Option<u16>>,
}

pub fn import<'a>(
    meshes: impl IntoIterator<Item = gltf::Mesh<'a>>,
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    skin_slots: &[u16],
    materials: &mut MaterialCooker,
    budget: &mut usize,
) -> Result<Geometry> {
    let mut geometry = Geometry {
        vertices: Vec::new(),
        indices: Vec::new(),
        material: MeshMaterial::default(),
        surfaces: None,
    };
    let mut surfaces = PrimitiveSurfaces {
        primitives: Vec::new(),
        slots: Vec::new(),
    };
    let mut needs_surfaces = false;
    for mesh in meshes {
        ensure!(
            mesh.primitives().len() > 0,
            "glTF skinned mesh contains no primitives"
        );
        for (index, primitive) in mesh.primitives().enumerate() {
            let context = || format!("glTF skinned mesh {} primitive {index}", mesh.index());
            let source_material = primitive.material();
            let material = materials
                .select(source_material, document.as_json())
                .with_context(context)?;
            let surface = geometry
                .append(primitive, document, buffers, skin_slots, material, budget)
                .with_context(context)?;
            needs_surfaces |= material.slot.is_some()
                || surface.sidedness == MeshSidedness::Double
                || (!surfaces.primitives.is_empty() && geometry.material != surface.material);
            geometry.material = surface.material;
            surfaces.primitives.push(surface);
            surfaces.slots.push(material.slot);
        }
    }
    if needs_surfaces {
        reserve_bytes(budget, 9 + 18 * surfaces.primitives.len())?;
        geometry.surfaces = Some(surfaces);
    } else {
        for vertex in &mut geometry.vertices {
            vertex.vertex.color[3] = 1.0;
        }
    }
    Ok(geometry)
}

impl Geometry {
    fn append(
        &mut self,
        primitive: gltf::Primitive<'_>,
        document: &gltf::Document,
        buffers: &[Vec<u8>],
        skin_slots: &[u16],
        material: PrimitiveMaterial,
        budget: &mut usize,
    ) -> Result<SkinPrimitive> {
        ensure!(
            primitive.mode() == Mode::Triangles,
            "only triangle-list glTF skins are supported"
        );
        ensure!(
            primitive.morph_targets().len() == 0,
            "glTF morph targets are not supported"
        );
        ensure!(
            !primitive.attributes().any(|(semantic, _)| {
                matches!(semantic, Semantic::Joints(1..) | Semantic::Weights(1..))
            }),
            "glTF skin supports only JOINTS_0 and WEIGHTS_0 influences"
        );
        for (semantic, kind, name) in [
            (Semantic::Joints(0), AccessorKind::Joints, "JOINTS_0"),
            (Semantic::Weights(0), AccessorKind::Weights, "WEIGHTS_0"),
        ] {
            let accessor = primitive
                .get(&semantic)
                .with_context(|| format!("missing glTF {name}"))?;
            let json = document.as_json();
            preflight::bounds(json, &json.accessors[accessor.index()], kind)
                .with_context(|| format!("glTF {name} accessor"))?;
        }

        let uv_selection = UvSelection::new(material.tex_coords);
        let uv_bytes_per_vertex = 8 * uv_selection.additional_count();
        let vertex_bytes = size_of::<SkinVertex>() + uv_bytes_per_vertex;
        let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
        let positions = reader.read_positions().context("missing glTF positions")?;
        let joints = reader
            .read_joints(0)
            .context("unreadable glTF JOINTS_0")?
            .into_u16();
        let weights = reader
            .read_weights(0)
            .context("unreadable glTF WEIGHTS_0")?
            .into_f32();
        let vertex_count = positions.len();
        ensure!(
            (1..=MAX_FILE_BYTES / vertex_bytes).contains(&vertex_count),
            "invalid glTF skin vertex count"
        );
        ensure!(
            joints.len() == vertex_count && weights.len() == vertex_count,
            "glTF joints and weights must match the vertex count"
        );

        let input_indices = reader.read_indices().map(|indices| indices.into_u32());
        let index_count = input_indices
            .as_ref()
            .map_or(vertex_count, ExactSizeIterator::len);
        ensure!(
            input_indices.is_some() || primitive.indices().is_none(),
            "unreadable glTF skin indices"
        );
        ensure!(
            index_count > 0 && index_count.is_multiple_of(3),
            "glTF skin indices must form a triangle list"
        );
        reserve_bytes(budget, index_count * size_of::<u32>())?;
        let output_vertex_count = if primitive.get(&Semantic::Normals).is_some() {
            vertex_count
        } else {
            index_count
        };
        reserve_bytes(budget, output_vertex_count * vertex_bytes)?;
        if uv_bytes_per_vertex > 0 {
            reserve_bytes(budget, 5)?;
        }
        let indices: Vec<_> = match input_indices {
            Some(indices) => indices.collect(),
            None => (0..vertex_count as u32).collect(),
        };
        ensure!(
            indices.iter().all(|index| (*index as usize) < vertex_count),
            "glTF skin index outside the vertex buffer"
        );

        let mut vertices = Vec::with_capacity(vertex_count);
        for ((position, mut joints), mut weights) in positions.zip(joints).zip(weights) {
            for joint in &mut joints {
                *joint = *skin_slots
                    .get(usize::from(*joint))
                    .context("glTF JOINTS_0 value outside the skin joint list")?;
            }
            for (slot, (joint, weight)) in joints.iter().zip(weights).enumerate() {
                ensure!(
                    (0.0..=1.0).contains(&weight),
                    "glTF skin weights must be in 0..=1"
                );
                ensure!(
                    weight == 0.0
                        || !(0..slot).any(|prior| weights[prior] > 0.0 && joints[prior] == *joint),
                    "glTF skin vertex repeats a weighted joint"
                );
            }
            let total = weights.iter().sum::<f32>();
            ensure!(total > 0.0, "glTF skin vertex has zero total weight");
            weights.iter_mut().for_each(|weight| *weight /= total);
            vertices.push(SkinVertex {
                vertex: MeshVertex {
                    position,
                    normal: [0.0; 3],
                    uv: [0.0; 2],
                    color: material.vertex_color.to_array(),
                },
                joints,
                weights,
            });
        }
        let mut uv_sets = uv_selection.read(
            &primitive,
            document.as_json(),
            |set| reader.read_tex_coords(set),
            vertices.iter_mut().map(|vertex| &mut vertex.vertex.uv),
        )?;
        if let Some(colors) = reader.read_colors(0).map(|colors| colors.into_rgba_f32()) {
            ensure!(
                colors.len() == vertex_count,
                "glTF colors must match the vertex count"
            );
            for (vertex, color) in vertices.iter_mut().zip(colors) {
                let color = crate::gltf_color::clamp_vertex_color(color)?;
                vertex.vertex.color = if material.slot.is_some() {
                    color
                } else {
                    (Vec4::from_array(color) * material.vertex_color).to_array()
                };
            }
        } else {
            ensure!(
                primitive.get(&Semantic::Colors(0)).is_none(),
                "glTF color buffer is unreadable"
            );
        }
        let base_vertex = self.vertices.len() as u32;
        if let Some(normals) = reader.read_normals() {
            ensure!(
                normals.len() == vertex_count,
                "glTF normals must match the vertex count"
            );
            for (vertex, normal) in vertices.iter_mut().zip(normals) {
                vertex.vertex.normal = normal;
            }
            self.vertices.append(&mut vertices);
            self.indices
                .extend(indices.into_iter().map(|index| base_vertex + index));
        } else {
            ensure!(
                primitive.get(&Semantic::Normals).is_none(),
                "unreadable glTF normals"
            );
            for triangle in indices.as_chunks::<3>().0 {
                let mut corners = triangle.map(|index| vertices[index as usize]);
                let [a, b, c] = corners.map(|vertex| Vec3::from_array(vertex.vertex.position));
                let normal = (b - a)
                    .cross(c - a)
                    .try_normalize()
                    .context("glTF triangle requires an authored normal")?;
                for corner in &mut corners {
                    corner.vertex.normal = normal.to_array();
                }
                self.vertices.extend(corners);
            }
            if let Some(sets) = &mut uv_sets {
                for channel in &mut sets.additional {
                    *channel = indices
                        .iter()
                        .map(|&index| channel[index as usize])
                        .collect();
                }
            }
            self.indices
                .extend(base_vertex..base_vertex + index_count as u32);
        }
        Ok(SkinPrimitive {
            vertex_count: output_vertex_count,
            index_count,
            material: material.factors,
            sidedness: if primitive.material().double_sided() {
                MeshSidedness::Double
            } else {
                MeshSidedness::Front
            },
            uv_sets,
        })
    }
}
