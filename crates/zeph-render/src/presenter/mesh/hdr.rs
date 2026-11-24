use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::{Mat3, Vec3};
use zeph_asset::{MeshSidedness, MeshVertex};
use zeph_rhi::LightingVertex;
use zeph_scene::{DrawInstance, Visual};

use crate::{
    Project,
    material_library::SurfaceMaterial,
    materials::{self, IndexedSurface},
    scene_lighting::{LightingMesh, MaterialPrimitive, append_flat},
};

use super::MeshSurfaces;
use crate::presenter::motion::HdrCorners;

#[derive(Default)]
pub(in crate::presenter) struct HdrMeshes {
    constants: HashMap<(u32, usize), usize>,
}

impl HdrMeshes {
    pub(in crate::presenter) fn append(
        &mut self,
        project: &Project,
        surfaces: &MeshSurfaces,
        instance: &DrawInstance,
        flat: &mut Vec<LightingVertex>,
        textured: &mut LightingMesh,
        mut motion: Option<&mut HdrCorners>,
    ) -> Result<()> {
        let (mesh_index, authored) = match instance.visual {
            Visual::Mesh(index) => (index, None),
            Visual::MaterialMesh { mesh, material } => (mesh, Some(material as usize)),
            _ => unreachable!("mesh instance expected"),
        };
        let mesh = project
            .meshes
            .get(mesh_index as usize)
            .context("missing cooked HDR mesh")?;
        let (center, scale) = materials::mesh_normalization(mesh);
        let model = instance.transform;
        let normals = Mat3::from_mat4(model).inverse().transpose();
        let transform = |vertex: MeshVertex| {
            let position = (Vec3::from_array(vertex.position) - center) * scale;
            (
                model.transform_point3(position),
                (normals * Vec3::from_array(vertex.normal)).normalize_or_zero(),
            )
        };
        let imported = surfaces.imported.get(&mesh_index);
        let mut start = 0;
        for (index, primitive) in mesh.primitives().iter().enumerate() {
            let end = start + primitive.indices.len();
            let material = authored
                .or_else(|| imported.and_then(|rows| rows[index].as_ref().map(|row| row.material)));
            let sidedness = if authored.is_some() {
                MeshSidedness::Legacy
            } else {
                primitive.sidedness
            };
            if sidedness != MeshSidedness::Legacy
                || material.is_some_and(|slot| {
                    textured.materials[slot].definition.uses_material_pipeline()
                })
            {
                let material = material.unwrap_or_else(|| {
                    *self
                        .constants
                        .entry((mesh_index, index))
                        .or_insert_with(|| {
                            let slot = textured.materials.len();
                            textured
                                .materials
                                .push(SurfaceMaterial::constant(primitive.material));
                            slot
                        })
                });
                let tangents = textured.materials[material]
                    .definition
                    .uses_normal_map()
                    .then(|| {
                        let all = if authored.is_some() {
                            project.tangents(mesh_index as usize)
                        } else {
                            project.imported_tangents(mesh_index as usize)
                        };
                        &all[start..end]
                    });
                textured.append(
                    MaterialPrimitive {
                        surface: IndexedSurface {
                            sidedness,
                            ..primitive.into()
                        },
                        material,
                        first_vertex: 0,
                        uv_sets: primitive.uv_sets.as_ref().filter(|_| authored.is_none()),
                        tangents,
                        sort_posed_faces: false,
                        motion_corners: motion
                            .as_deref_mut()
                            .map(|corners| (&mut corners.materials, start)),
                    },
                    model,
                    transform,
                );
            } else {
                let definition = material.map(|slot| &textured.materials[slot].definition);
                append_flat(primitive.into(), definition, transform, flat);
                if let Some(corners) = &mut motion {
                    corners.flat.extend(start..end);
                }
            }
            start = end;
        }
        Ok(())
    }
}
